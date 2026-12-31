//! The formatting language of `printf` and `scanf`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Where conversions get their arguments.
pub trait Args {
    type Error;
    fn int(&mut self) -> Result<u64, Self::Error>;
    fn float(&mut self) -> Result<f64, Self::Error>;
    /// Text at an address; at most `max` characters are needed.
    fn text(&mut self, at: u64, wide: bool, max: Option<usize>) -> Result<Vec<u8>, Self::Error>;
    /// `%n`
    fn count(&mut self, at: u64, n: u32) -> Result<(), Self::Error>;
}

#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
}

const MOST: usize = 1 << 16;

fn number(spec: &[u8], i: &mut usize) -> usize {
    let mut n = 0usize;
    while let Some(d) = spec.get(*i).filter(|b| b.is_ascii_digit()) {
        n = (n * 10 + usize::from(d - b'0')).min(MOST);
        *i += 1;
    }
    n
}

/// `wide`: whether `%s` without a size means wide text, as in `wprintf`.
pub fn print<A: Args>(spec: &[u8], wide: bool, args: &mut A) -> Result<Vec<u8>, A::Error> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < spec.len() {
        if spec[i] != b'%' {
            out.push(spec[i]);
            i += 1;
            continue;
        }
        i += 1;
        let mut s = Spec::default();
        while let Some(flag) = spec.get(i) {
            match flag {
                b'-' => s.left = true,
                b'+' => s.plus = true,
                b' ' => s.space = true,
                b'#' => s.alternate = true,
                b'0' => s.zero = true,
                _ => break,
            }
            i += 1;
        }
        if spec.get(i) == Some(&b'*') {
            let n = args.int()? as i32;
            s.left |= n < 0;
            s.width = (n.unsigned_abs() as usize).min(MOST);
            i += 1;
        } else {
            s.width = number(spec, &mut i);
        }
        if spec.get(i) == Some(&b'.') {
            i += 1;
            s.precision = if spec.get(i) == Some(&b'*') {
                i += 1;
                usize::try_from(args.int()? as i32).ok().map(|n| n.min(MOST))
            } else {
                Some(number(spec, &mut i))
            };
        }
        // On Windows `long` has 32 bits.
        let (mut bytes, mut text_wide) = (4, wide);
        loop {
            let rest = &spec[i.min(spec.len())..];
            let len = if rest.starts_with(b"I64") {
                bytes = 8;
                3
            } else if rest.starts_with(b"I32") {
                3
            } else if rest.starts_with(b"ll") || rest.starts_with(b"hh") {
                bytes = if rest[0] == b'l' { 8 } else { 1 };
                2
            } else {
                match rest.first() {
                    Some(b'l' | b'w') => text_wide = true,
                    Some(b'h') => (bytes, text_wide) = (2, false),
                    Some(b'I' | b'z' | b'j' | b't') => bytes = 8,
                    Some(b'L' | b'F' | b'N') if rest.len() > 1 && rest[0] == b'L' => {}
                    _ => break,
                }
                1
            };
            i += len;
        }
        let Some(&kind) = spec.get(i) else { break };
        i += 1;
        match kind {
            b'%' => out.push(b'%'),
            b'd' | b'i' => {
                let v = args.int()?;
                let shift = 64 - 8 * bytes;
                let v = ((v << shift) as i64) >> shift;
                let digits = format!("{}", v.unsigned_abs());
                integer(&mut out, &s, sign(v < 0, &s), digits);
            }
            b'u' | b'x' | b'X' | b'o' | b'b' => {
                let v = args.int()? & (u64::MAX >> (64 - 8 * bytes));
                let (prefix, digits) = match kind {
                    b'u' => ("", format!("{v}")),
                    b'x' => ("0x", format!("{v:x}")),
                    b'X' => ("0X", format!("{v:X}")),
                    b'b' => ("0b", format!("{v:b}")),
                    _ => ("0", format!("{v:o}")),
                };
                integer(&mut out, &s, if s.alternate && v != 0 { prefix } else { "" }, digits);
            }
            b'p' => {
                let v = args.int()?;
                pad(&mut out, &s, "", format!("{v:016X}").as_bytes(), false);
            }
            b'c' | b'C' => {
                let v = args.int()?;
                let wide = text_wide != (kind == b'C');
                let mut utf8 = [0; 4];
                let text: &[u8] = match char::from_u32(v as u32 & 0xFFFF).filter(|_| wide) {
                    Some(c) => c.encode_utf8(&mut utf8).as_bytes(),
                    None => &[v as u8],
                };
                pad(&mut out, &s, "", text, false);
            }
            b's' | b'S' => {
                let at = args.int()?;
                let wide = text_wide != (kind == b'S');
                let mut text = if at == 0 { b"(null)".to_vec() } else { args.text(at, wide, s.precision)? };
                text.truncate(s.precision.unwrap_or(usize::MAX));
                pad(&mut out, &s, "", &text, false);
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                let v = args.float()?;
                let prefix = sign(v.is_sign_negative(), &s);
                let text = float(v.abs(), kind.to_ascii_lowercase(), &s);
                let text = if kind.is_ascii_uppercase() { text.to_ascii_uppercase() } else { text };
                pad(&mut out, &s, prefix, text.as_bytes(), s.zero && v.is_finite());
            }
            b'n' => {
                let at = args.int()?;
                args.count(at, out.len() as u32)?;
            }
            other => out.push(other),
        }
        if out.len() > 1 << 22 {
            break;
        }
    }
    Ok(out)
}

fn sign(negative: bool, s: &Spec) -> &'static str {
    match (negative, s.plus, s.space) {
        (true, ..) => "-",
        (_, true, _) => "+",
        (.., true) => " ",
        _ => "",
    }
}

fn integer(out: &mut Vec<u8>, s: &Spec, prefix: &str, digits: String) {
    let least = s.precision.unwrap_or(1);
    let digits = if digits == "0" && least == 0 { String::new() } else { format!("{digits:0>least$}") };
    pad(out, s, prefix, digits.as_bytes(), s.zero && s.precision.is_none());
}

fn pad(out: &mut Vec<u8>, s: &Spec, prefix: &str, text: &[u8], zero: bool) {
    let shown = core::str::from_utf8(text).map_or(text.len(), |t| t.chars().count());
    let missing = s.width.saturating_sub(prefix.len() + shown);
    let mut fill = |n, b| out.resize(out.len() + n, b);
    if !s.left && !zero {
        fill(missing, b' ');
    }
    out.extend(prefix.bytes());
    if !s.left && zero {
        out.resize(out.len() + missing, b'0');
    }
    out.extend(text);
    if s.left {
        out.resize(out.len() + missing, b' ');
    }
}

fn exponent(v: f64, precision: usize) -> (String, i32) {
    let text = format!("{v:.precision$e}");
    match text.split_once('e') {
        Some((digits, power)) => (digits.into(), power.parse().unwrap_or(0)),
        None => (text, 0),
    }
}

fn float(v: f64, kind: u8, s: &Spec) -> String {
    if !v.is_finite() {
        return if v.is_nan() { "nan" } else { "inf" }.into();
    }
    let precision = s.precision.unwrap_or(6).min(1100);
    let power = |digits: String, p: i32| format!("{digits}e{}{:02}", if p < 0 { '-' } else { '+' }, p.unsigned_abs());
    match kind {
        b'f' => {
            let text = format!("{v:.precision$}");
            if s.alternate && precision == 0 { text + "." } else { text }
        }
        b'e' => {
            let (digits, p) = exponent(v, precision);
            power(digits, p)
        }
        b'g' => {
            let precision = precision.max(1);
            let (digits, p) = exponent(v, precision - 1);
            let trim = |t: String| if s.alternate || !t.contains('.') { t } else { t.trim_end_matches('0').trim_end_matches('.').into() };
            if p < -4 || p >= precision as i32 {
                power(trim(digits), p)
            } else {
                trim(format!("{v:.*}", (precision as i32 - 1 - p) as usize))
            }
        }
        _ => {
            let bits = v.to_bits();
            let (e, m) = ((bits >> 52) as i32, bits & ((1 << 52) - 1));
            let digits = format!("{m:013x}");
            let digits = digits.trim_end_matches('0');
            let dot = if digits.is_empty() { "" } else { "." };
            format!("0x{}{dot}{digits}p{:+}", u8::from(e > 0), if e > 0 { e - 1023 } else if m > 0 { -1022 } else { 0 })
        }
    }
}

/// What `scanf` wants stored.
#[derive(Debug, PartialEq)]
pub enum Found {
    Int(u64, usize),
    Float(f64, usize),
    Text(Vec<u8>, bool),
}

/// Results in order, and how much input was used.  The flag says that the
/// input ended before the first conversion.
pub fn scan(spec: &[u8], input: &[u8]) -> (Vec<Found>, usize, bool) {
    let (mut found, mut i, mut at) = (Vec::new(), 0, 0);
    let mut early = false;
    let skip = |at: &mut usize| {
        while input.get(*at).is_some_and(u8::is_ascii_whitespace) {
            *at += 1;
        }
    };
    while i < spec.len() {
        let c = spec[i];
        i += 1;
        if c.is_ascii_whitespace() {
            skip(&mut at);
            continue;
        }
        if c != b'%' || spec.get(i) == Some(&b'%') {
            if c == b'%' {
                i += 1;
                skip(&mut at);
            }
            if input.get(at) != Some(&c) {
                break;
            }
            at += 1;
            continue;
        }
        let discard = spec.get(i) == Some(&b'*');
        i += usize::from(discard);
        let width = match number(spec, &mut i) {
            0 => usize::MAX,
            n => n,
        };
        let (mut bytes, mut long) = (4, false);
        while let Some(m @ (b'h' | b'l' | b'L' | b'I' | b'z' | b'j' | b't' | b'w' | b'6' | b'3' | b'2' | b'4')) = spec.get(i) {
            bytes = match (m, bytes) {
                (b'h', 2) => 1,
                (b'h', _) => 2,
                (b'l', _) if long => 8,
                (b'I' | b'z' | b'j' | b't', _) => 8,
                (b'3', _) => 4,
                (_, b) => b,
            };
            long |= matches!(m, b'l' | b'L' | b'w');
            i += 1;
        }
        let Some(&kind) = spec.get(i) else { break };
        i += 1;
        if kind == b'n' {
            found.push(Found::Int(at as u64, 4));
            continue;
        }
        if !matches!(kind, b'c' | b'[') {
            skip(&mut at);
        }
        let rest = &input[at.min(input.len())..];
        let rest = &rest[..rest.len().min(width)];
        if rest.is_empty() {
            early = found.is_empty();
            break;
        }
        let (item, used) = match kind {
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'p' => {
                let radix = match kind {
                    b'i' => 0,
                    b'x' | b'X' | b'p' => 16,
                    b'o' => 8,
                    _ => 10,
                };
                let (v, used) = parse_int(rest, radix);
                (Found::Int(v, if kind == b'p' { 8 } else { bytes }), used)
            }
            b'f' | b'e' | b'g' | b'E' | b'G' | b'a' => {
                let (v, used) = parse_float(rest);
                (Found::Float(v, if long { 8 } else { 4 }), used)
            }
            b's' => {
                let used = rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len());
                (Found::Text(rest[..used].to_vec(), true), used)
            }
            b'c' => {
                let n = if width == usize::MAX { 1 } else { width };
                if rest.len() < n {
                    break;
                }
                (Found::Text(rest[..n].to_vec(), false), n)
            }
            b'[' => {
                let not = spec.get(i) == Some(&b'^');
                i += usize::from(not);
                let start = i;
                while i < spec.len() && (spec[i] != b']' || i == start) {
                    i += 1;
                }
                let set = &spec[start..i.min(spec.len())];
                i += 1;
                let within = |b: u8| {
                    (0..set.len()).any(|k| set[k] == b || k + 2 < set.len() && set[k + 1] == b'-' && (set[k]..=set[k + 2]).contains(&b))
                };
                let used = rest.iter().position(|&b| within(b) == not).unwrap_or(rest.len());
                (Found::Text(rest[..used].to_vec(), true), used)
            }
            _ => break,
        };
        if used == 0 {
            break;
        }
        at += used;
        if !discard {
            found.push(item);
        }
    }
    (found, at, early)
}

/// `strtol` and family: value and bytes used, sign included.
pub fn parse_int(text: &[u8], radix: u32) -> (u64, usize) {
    let mut at = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let hex = text[at..].len() > 2 && text[at..][..2].eq_ignore_ascii_case(b"0x") && text[at + 2].is_ascii_hexdigit();
    let radix = match radix {
        0 if hex => 16,
        0 if text.get(at) == Some(&b'0') => 8,
        0 => 10,
        r => r.clamp(2, 36),
    };
    if radix == 16 && hex {
        at += 2;
    }
    let (start, mut v) = (at, 0u64);
    while let Some(d) = text.get(at).and_then(|&b| char::from(b).to_digit(radix)) {
        v = v.saturating_mul(radix.into()).saturating_add(d.into());
        at += 1;
    }
    if at == start {
        return (0, 0);
    }
    (if text[0] == b'-' { v.wrapping_neg() } else { v }, at)
}

pub fn parse_float(text: &[u8]) -> (f64, usize) {
    // The longest start that is a number.
    let digits = |at: usize| text[at.min(text.len())..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut at = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    for (word, len) in [(&b"infinity"[..], 8), (b"inf", 3), (b"nan", 3)] {
        if text[at..].len() >= len && text[at..at + len].eq_ignore_ascii_case(word) {
            let v = if len == 3 && word[0] == b'n' { f64::NAN } else { f64::INFINITY };
            return (if text[0] == b'-' { -v } else { v }, at + len);
        }
    }
    let whole = digits(at);
    at += whole;
    let mut fraction = 0;
    if text.get(at) == Some(&b'.') {
        fraction = digits(at + 1);
        at += if whole + fraction > 0 { 1 + fraction } else { 0 };
    }
    if whole + fraction == 0 {
        return (0.0, 0);
    }
    if matches!(text.get(at), Some(b'e' | b'E')) {
        let signed = usize::from(matches!(text.get(at + 1), Some(b'+' | b'-')));
        let n = digits(at + 1 + signed);
        at += if n > 0 { 1 + signed + n } else { 0 };
    }
    (core::str::from_utf8(&text[..at]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0), at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    struct List(Vec<f64>);
    impl Args for List {
        type Error = ();
        fn int(&mut self) -> Result<u64, ()> {
            Ok(self.0.remove(0) as i64 as u64)
        }
        fn float(&mut self) -> Result<f64, ()> {
            Ok(self.0.remove(0))
        }
        fn text(&mut self, _: u64, _: bool, _: Option<usize>) -> Result<Vec<u8>, ()> {
            Ok(b"text".to_vec())
        }
        fn count(&mut self, _: u64, _: u32) -> Result<(), ()> {
            Ok(())
        }
    }

    fn p(spec: &str, args: &[f64]) -> String {
        String::from_utf8(print(spec.as_bytes(), false, &mut List(args.to_vec())).unwrap()).unwrap()
    }

    #[test]
    fn prints_like_c() {
        assert_eq!(p("%d|%5d|%-5d|%05d|%+d", &[-1.0, 42.0, 42.0, -42.0, 7.0]), "-1|   42|42   |-0042|+7");
        assert_eq!(p("%x %#X %o %.3d %.0d|", &[255.0, 255.0, 8.0, 5.0, 0.0]), "ff 0XFF 10 005 |");
        assert_eq!(p("%f %.2f %8.3f %-8.1f| %08.2f", &[1.5, 2.345, 1.0, 2.25, -1.5]), "1.500000 2.35    1.000 2.2     | -0001.50");
        assert_eq!(p("%g %g %g %g %e", &[100000.0, 1e6, 0.0001, 1.5, 12345.678]), "100000 1e+06 0.0001 1.5 1.234568e+04");
        assert_eq!(p("%s|%6s|%-6s|%.2s|%c|%%", &[1.0, 1.0, 1.0, 1.0, 65.0]), "text|  text|text  |te|A|%");
        assert_eq!(p("%*d %lld %hhd", &[4.0, 1.0, -5e12, 257.0]), "   1 -5000000000000 1");
    }

    #[test]
    fn scans_like_c() {
        let (found, used, _) = scan(b"%d %x,%s %lf %c%n", b" -5 ff,word 2.5e1 zz");
        assert_eq!(
            found,
            vec![
                Found::Int(-5i64 as u64, 4),
                Found::Int(255, 4),
                Found::Text(b"word".to_vec(), true),
                Found::Float(25.0, 8),
                Found::Text(b"z".to_vec(), false),
                Found::Int(19, 4)
            ]
        );
        assert_eq!(used, 19);
        assert!(scan(b"%d", b"  ").2);
        assert_eq!(scan(b"%[^,],%d", b"ab c,3").0.len(), 2);
    }
}
