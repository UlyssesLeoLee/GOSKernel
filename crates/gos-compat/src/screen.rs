//! A text terminal: the screen with its control sequences, and the line
//! discipline between keyboard and program.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use gos_protocol::keys::{Key, KeyPress, Named, CTRL};

pub const COLS: usize = 80;
pub const ROWS: usize = 25;
const HISTORY: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Cell {
    /// `\0` for the right half of a wide character.
    pub ch: char,
    /// Colours 0 to 15.
    pub fg: u8,
    pub bg: u8,
}

type Line = Vec<Cell>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Pen {
    fg: u8,
    bg: u8,
    bold: bool,
    inverse: bool,
}

const PLAIN: Pen = Pen { fg: 7, bg: 0, bold: false, inverse: false };

enum State {
    Text,
    Escape,
    /// After `ESC [`: collected parameter bytes.
    Csi(String),
    /// After `ESC ]`.
    Osc(String),
    /// A character-set selection takes one more byte.
    Skip,
}

pub struct Screen {
    lines: Vec<Line>,
    history: VecDeque<Line>,
    /// The main screen while a full-screen program shows the other one.
    main: Option<(Vec<Line>, (usize, usize))>,
    row: usize,
    col: usize,
    saved: (usize, usize),
    pen: Pen,
    /// Scrolling region, inclusive.
    region: (usize, usize),
    state: State,
    utf8: Vec<u8>,
    pub cursor_shown: bool,
    pub title: Option<String>,
    /// Lines scrolled back.
    back: usize,
    /// Grows with every change.
    pub revision: u64,
    /// Answers to status queries.
    replies: Vec<u8>,
}

fn blank(pen: Pen) -> Cell {
    Cell { ch: ' ', fg: 7, bg: pen.bg }
}

pub fn width(c: char) -> usize {
    match c as u32 {
        0x300..=0x36F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

impl Default for Screen {
    fn default() -> Self {
        Self::new()
    }
}

impl Screen {
    pub fn new() -> Self {
        Screen {
            lines: vec![vec![blank(PLAIN); COLS]; ROWS],
            history: VecDeque::new(),
            main: None,
            row: 0,
            col: 0,
            saved: (0, 0),
            pen: PLAIN,
            region: (0, ROWS - 1),
            state: State::Text,
            utf8: Vec::new(),
            cursor_shown: true,
            title: None,
            back: 0,
            revision: 1,
            replies: Vec::new(),
        }
    }

    /// Visible line `row`, taking the scroll position into account.
    pub fn line(&self, row: usize) -> &[Cell] {
        let hidden = self.history.len() - self.back;
        match self.history.get(hidden + row) {
            Some(line) => line,
            None => &self.lines[hidden + row - self.history.len()],
        }
    }

    /// Row and column of the cursor, unless it is hidden or scrolled away.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        let row = self.row + self.back;
        (self.cursor_shown && row < ROWS).then_some((row, self.col.min(COLS - 1)))
    }

    /// Position regardless of visibility.
    pub fn position(&self) -> (usize, usize) {
        (self.row, self.col.min(COLS - 1))
    }

    pub fn scroll(&mut self, up: i32) {
        self.back = (self.back as i64 + i64::from(up)).clamp(0, self.history.len() as i64) as usize;
        self.revision += 1;
    }

    /// All text so far, for tests and for copying.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for line in self.history.iter().chain(&self.lines) {
            let text: String = line.iter().filter(|c| c.ch != '\0').map(|c| c.ch).collect();
            out.push_str(text.trim_end());
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out
    }

    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
        self.back = 0;
        self.revision += 1;
    }

    fn byte(&mut self, b: u8) {
        if b < 0x80 {
            self.utf8.clear();
            return self.put(b as char);
        }
        if b >= 0xC0 {
            self.utf8.clear();
        }
        self.utf8.push(b);
        match core::str::from_utf8(&self.utf8) {
            Ok(text) => {
                let c = text.chars().next().unwrap_or('?');
                self.utf8.clear();
                self.put(c);
            }
            Err(e) if e.error_len().is_some() || self.utf8.len() >= 4 => {
                self.utf8.clear();
                self.put('\u{FFFD}');
            }
            Err(_) => {}
        }
    }

    fn put(&mut self, c: char) {
        match core::mem::replace(&mut self.state, State::Text) {
            State::Text => self.text_char(c),
            State::Skip => {}
            State::Escape => match c {
                '[' => self.state = State::Csi(String::new()),
                ']' => self.state = State::Osc(String::new()),
                '(' | ')' | '#' => self.state = State::Skip,
                '7' => self.saved = (self.row, self.col),
                '8' => (self.row, self.col) = self.saved,
                'M' if self.row == self.region.0 => self.shift(self.region.0, 1, false),
                'M' => self.row = self.row.saturating_sub(1),
                'D' => self.feed(),
                'E' => {
                    self.col = 0;
                    self.feed();
                }
                'c' => *self = Screen { revision: self.revision, ..Screen::new() },
                _ => {}
            },
            State::Csi(mut params) => match c {
                '\u{40}'..='\u{7E}' => self.control(c, &params),
                _ if params.len() < 64 => {
                    params.push(c);
                    self.state = State::Csi(params);
                }
                _ => {}
            },
            State::Osc(mut text) => match c {
                '\u{7}' => self.osc(&text),
                '\\' if text.ends_with('\u{1B}') => {
                    text.pop();
                    self.osc(&text);
                }
                _ if text.len() < 256 => {
                    text.push(c);
                    self.state = State::Osc(text);
                }
                _ => {}
            },
        }
    }

    fn osc(&mut self, text: &str) {
        if let Some(title) = text.strip_prefix("0;").or(text.strip_prefix("2;")) {
            self.title = Some(title.into());
        }
    }

    fn text_char(&mut self, c: char) {
        match c {
            '\u{1B}' => self.state = State::Escape,
            '\n' | '\u{B}' | '\u{C}' => self.feed(),
            '\r' => self.col = 0,
            '\u{8}' => self.col = self.col.min(COLS - 1).saturating_sub(1),
            '\t' => self.col = (self.col / 8 * 8 + 8).min(COLS - 1),
            '\0'..='\u{1F}' | '\u{7F}' => {}
            _ => {
                let w = width(c);
                if w == 0 {
                    return;
                }
                if self.col + w > COLS {
                    self.col = 0;
                    self.feed();
                }
                let Pen { mut fg, mut bg, bold, inverse } = self.pen;
                if bold && fg < 8 {
                    fg += 8;
                }
                if inverse {
                    (fg, bg) = (bg, fg);
                }
                let line = &mut self.lines[self.row];
                line[self.col] = Cell { ch: c, fg, bg };
                if w == 2 {
                    line[self.col + 1] = Cell { ch: '\0', fg, bg };
                }
                self.col += w;
            }
        }
    }

    fn feed(&mut self) {
        if self.row == self.region.1 {
            if self.region.0 == 0 && self.main.is_none() {
                self.history.push_back(self.lines[0].clone());
                if self.history.len() > HISTORY {
                    self.history.pop_front();
                }
            }
            self.shift(self.region.0, 1, true);
        } else if self.row < ROWS - 1 {
            self.row += 1;
        }
    }

    /// Move the lines from `from` to the region's end up or down.
    fn shift(&mut self, from: usize, count: usize, up: bool) {
        let end = self.region.1;
        if from > end {
            return;
        }
        for _ in 0..count.min(end - from + 1) {
            let empty = vec![blank(self.pen); COLS];
            if up {
                self.lines.remove(from);
                self.lines.insert(end, empty);
            } else {
                self.lines.remove(end);
                self.lines.insert(from, empty);
            }
        }
    }

    fn erase(&mut self, row: usize, from: usize, to: usize) {
        let empty = blank(self.pen);
        self.lines[row][from.min(COLS)..to.min(COLS)].fill(empty);
    }

    fn control(&mut self, c: char, params: &str) {
        let private = params.starts_with(['?', '>', '=', '!']);
        let list: Vec<usize> = params.trim_start_matches(['?', '>', '=', '!']).split([';', ':']).map(|p| p.parse().unwrap_or(0)).collect();
        let first = list[0];
        let n = first.clamp(1, 1000);
        let col = self.col.min(COLS - 1);
        match c {
            'h' | 'l' if private => {
                for mode in list {
                    match mode {
                        25 => self.cursor_shown = c == 'h',
                        47 | 1047 | 1049 => self.alternate(c == 'h'),
                        _ => {}
                    }
                }
            }
            _ if private => {}
            'A' => self.row = self.row.saturating_sub(n),
            'B' | 'e' => self.row = (self.row + n).min(ROWS - 1),
            'C' | 'a' => self.col = (col + n).min(COLS - 1),
            'D' => self.col = col.saturating_sub(n),
            'E' => (self.row, self.col) = ((self.row + n).min(ROWS - 1), 0),
            'F' => (self.row, self.col) = (self.row.saturating_sub(n), 0),
            'G' | '`' => self.col = (n - 1).min(COLS - 1),
            'd' => self.row = (n - 1).min(ROWS - 1),
            'H' | 'f' => {
                self.row = (n - 1).min(ROWS - 1);
                self.col = (list.get(1).copied().unwrap_or(1).max(1) - 1).min(COLS - 1);
            }
            'J' => {
                let (from, to) = match first {
                    0 => (self.row + 1, ROWS),
                    1 => (0, self.row),
                    _ => (0, ROWS),
                };
                (from..to).for_each(|r| self.erase(r, 0, COLS));
                match first {
                    0 => self.erase(self.row, col, COLS),
                    1 => self.erase(self.row, 0, col + 1),
                    _ => {}
                }
            }
            'K' => match first {
                0 => self.erase(self.row, col, COLS),
                1 => self.erase(self.row, 0, col + 1),
                _ => self.erase(self.row, 0, COLS),
            },
            'X' => self.erase(self.row, col, col + n),
            'P' | '@' => {
                let (empty, n) = (blank(self.pen), n.min(COLS - col));
                let line = &mut self.lines[self.row];
                if c == 'P' {
                    line.drain(col..col + n);
                    line.resize(COLS, empty);
                } else {
                    line.splice(col..col, vec![empty; n]);
                    line.truncate(COLS);
                }
            }
            'L' => self.shift(self.row, n, false),
            'M' => self.shift(self.row, n, true),
            'S' => self.shift(self.region.0, n, true),
            'T' => self.shift(self.region.0, n, false),
            'r' => {
                let bottom = list.get(1).copied().filter(|&b| b > 0).unwrap_or(ROWS).min(ROWS);
                if n < bottom {
                    self.region = (n - 1, bottom - 1);
                    (self.row, self.col) = (0, 0);
                }
            }
            's' => self.saved = (self.row, self.col),
            'u' => (self.row, self.col) = self.saved,
            'n' if first == 6 => self.replies.extend(format!("\x1B[{};{}R", self.row + 1, col + 1).bytes()),
            'c' => self.replies.extend(b"\x1B[?6c"),
            'm' => self.style(&list),
            _ => {}
        }
    }

    fn alternate(&mut self, on: bool) {
        if on && self.main.is_none() {
            let other = vec![vec![blank(PLAIN); COLS]; ROWS];
            self.main = Some((core::mem::replace(&mut self.lines, other), (self.row, self.col)));
        } else if let Some((lines, at)) = (!on).then(|| self.main.take()).flatten() {
            self.lines = lines;
            (self.row, self.col) = at;
            self.region = (0, ROWS - 1);
        }
    }

    fn style(&mut self, list: &[usize]) {
        let mut it = list.iter().copied();
        while let Some(code) = it.next() {
            match code {
                0 => self.pen = PLAIN,
                1 => self.pen.bold = true,
                22 => self.pen.bold = false,
                7 => self.pen.inverse = true,
                27 => self.pen.inverse = false,
                30..=37 => self.pen.fg = (code - 30) as u8,
                39 => self.pen.fg = PLAIN.fg,
                40..=47 => self.pen.bg = (code - 40) as u8,
                49 => self.pen.bg = PLAIN.bg,
                90..=97 => self.pen.fg = (code - 82) as u8,
                100..=107 => self.pen.bg = (code - 92) as u8,
                38 | 48 => {
                    let color = match it.next() {
                        Some(5) => palette(it.next().unwrap_or(7)),
                        Some(2) => {
                            let mut part = || it.next().unwrap_or(0).min(255);
                            nearest(part(), part(), part())
                        }
                        _ => continue,
                    };
                    if code == 38 { self.pen.fg = color } else { self.pen.bg = color }
                }
                _ => {}
            }
        }
    }

    /// Colours as a Windows console attribute.
    pub fn attribute(&self) -> u8 {
        let swap = |c: u8| c & 0b1010 | c >> 2 & 1 | (c & 1) << 2;
        swap(self.pen.fg | u8::from(self.pen.bold) << 3) | swap(self.pen.bg) << 4
    }

    pub fn set_attribute(&mut self, attribute: u8) {
        let swap = |c: u8| c & 0b1010 | c >> 2 & 1 | (c & 1) << 2;
        self.pen = Pen { fg: swap(attribute & 15), bg: swap(attribute >> 4), bold: false, inverse: false };
    }
}

/// One of 256 colours as one of 16.
fn palette(index: usize) -> u8 {
    match index {
        0..=15 => index as u8,
        16..=231 => {
            let level = |n: usize| if n == 0 { 0 } else { 55 + 40 * n };
            let i = index - 16;
            nearest(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => {
            let grey = 8 + 10 * index.saturating_sub(232).min(23);
            nearest(grey, grey, grey)
        }
    }
}

pub const COLORS: [u32; 16] = [
    0x0C0C14, 0xCD3131, 0x0DBC79, 0xE5E510, 0x4080F0, 0xBC3FBC, 0x11A8CD, 0xD8D8E0, 0x666666, 0xF14C4C, 0x23D18B, 0xF5F543,
    0x6CA6FF, 0xD670D6, 0x29B8DB, 0xFFFFFF,
];

fn nearest(r: usize, g: usize, b: usize) -> u8 {
    let away = |c: u32| {
        let part = |shift: u32, v: usize| (i64::from(c >> shift & 255) - v as i64).pow(2);
        part(16, r) + part(8, g) + part(0, b)
    };
    (0..16u8).min_by_key(|&i| away(COLORS[usize::from(i)])).unwrap_or(7)
}

// Mode bits, as in Linux' termios.
pub const ICRNL: u32 = 0o400;
pub const OPOST: u32 = 1;
pub const ISIG: u32 = 1;
pub const ICANON: u32 = 2;
pub const ECHO: u32 = 8;

/// Screen and keyboard of one running program.
pub struct Terminal {
    pub screen: Screen,
    pub iflag: u32,
    pub oflag: u32,
    pub cflag: u32,
    pub lflag: u32,
    pub cc: [u8; 19],
    /// The line being typed.
    line: Vec<u8>,
    /// What a program can read now: whole lines, or single keys in raw mode.
    /// An empty entry is the end of input.
    ready: VecDeque<Vec<u8>>,
    /// Also show output here: the kernel mirrors it to the serial port.
    pub mirror: Option<Vec<u8>>,
}

/// What a key press did beyond producing input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    /// Ctrl+C.
    Stop,
    /// Ctrl+\.
    Quit,
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal {
    pub fn new() -> Self {
        let mut cc = [0; 19];
        cc[..11].copy_from_slice(&[3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26]);
        Terminal {
            screen: Screen::new(),
            iflag: 0o2400,
            oflag: 5,
            cflag: 0o277,
            lflag: 0o105073,
            cc,
            line: Vec::new(),
            ready: VecDeque::new(),
            mirror: None,
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Some(mirror) = &mut self.mirror {
            mirror.extend_from_slice(bytes);
        }
        if self.oflag & OPOST == 0 {
            self.screen.write(bytes);
        } else {
            for part in bytes.split_inclusive(|&b| b == b'\n') {
                match part.strip_suffix(b"\n") {
                    Some(text) => {
                        self.screen.write(text);
                        self.screen.write(b"\r\n");
                    }
                    None => self.screen.write(part),
                }
            }
        }
        let replies = core::mem::take(&mut self.screen.replies);
        if !replies.is_empty() {
            self.ready.push_back(replies);
        }
    }

    pub fn readable(&self) -> bool {
        !self.ready.is_empty()
    }

    /// `None` when there is nothing yet; empty at the end of input.
    pub fn read(&mut self, max: usize) -> Option<Vec<u8>> {
        let mut out = self.ready.pop_front()?;
        if self.lflag & ICANON == 0 {
            while out.len() < max {
                let Some(more) = self.ready.pop_front() else { break };
                out.extend(more);
            }
        }
        if out.len() > max {
            self.ready.push_front(out.split_off(max));
        }
        Some(out)
    }

    pub fn drop_input(&mut self) {
        self.ready.clear();
        self.line.clear();
    }

    pub fn paste(&mut self, text: &str) {
        for c in text.chars() {
            let key = if c == '\n' { Key::Named(Named::Enter) } else { Key::Char(c) };
            self.press(KeyPress { key, mods: 0 });
        }
    }

    pub fn press(&mut self, press: KeyPress) -> Option<Interrupt> {
        let mut text = [0; 4];
        let bytes: &[u8] = match press.key {
            Key::Char(c) if press.has(CTRL) => match c.to_ascii_uppercase() {
                c @ '@'..='_' => {
                    text[0] = c as u8 & 0x1F;
                    &text[..1]
                }
                _ => return None,
            },
            Key::Char(c) => c.encode_utf8(&mut text).as_bytes(),
            Key::Named(name) => match name {
                Named::Enter => b"\r",
                Named::Backspace => b"\x7F",
                Named::Tab => b"\t",
                Named::Escape => b"\x1B",
                Named::Up => b"\x1B[A",
                Named::Down => b"\x1B[B",
                Named::Right => b"\x1B[C",
                Named::Left => b"\x1B[D",
                Named::Home => b"\x1B[H",
                Named::End => b"\x1B[F",
                Named::Delete => b"\x1B[3~",
                Named::PageUp => b"\x1B[5~",
                Named::PageDown => b"\x1B[6~",
                _ => return None,
            },
        };
        if self.lflag & ISIG != 0 {
            let stop = match bytes {
                [b] if *b == self.cc[0] => Some(Interrupt::Stop),
                [b] if *b == self.cc[1] => Some(Interrupt::Quit),
                _ => None,
            };
            if stop.is_some() {
                self.drop_input();
                if self.lflag & ECHO != 0 {
                    self.write(b"^C\n");
                }
                return stop;
            }
        }
        let enter = bytes == b"\r" && self.iflag & ICRNL != 0;
        if self.lflag & ICANON == 0 {
            self.ready.push_back(if enter { b"\n".to_vec() } else { bytes.to_vec() });
            if self.lflag & ECHO != 0 {
                let echo = if enter { b"\n".to_vec() } else { bytes.to_vec() };
                self.write(&echo);
            }
            return None;
        }
        match bytes {
            _ if enter => {
                self.line.push(b'\n');
                self.ready.push_back(core::mem::take(&mut self.line));
                self.echo(b"\n");
            }
            [0x7F] => self.rub_out(),
            [b] if *b == self.cc[3] => {
                while !self.line.is_empty() {
                    self.rub_out();
                }
            }
            [b] if *b == self.cc[4] => self.ready.push_back(core::mem::take(&mut self.line)),
            [0x1B, ..] => {}
            [b] if *b < 0x20 && *b != b'\t' => {}
            _ => {
                self.line.extend_from_slice(bytes);
                let bytes = bytes.to_vec();
                self.echo(&bytes);
            }
        }
        None
    }

    fn echo(&mut self, bytes: &[u8]) {
        if self.lflag & ECHO != 0 {
            self.write(bytes);
        }
    }

    /// Take back the last character typed.
    fn rub_out(&mut self) {
        let text = core::str::from_utf8(&self.line).unwrap_or("");
        let Some(c) = text.chars().next_back() else {
            self.line.clear();
            return;
        };
        self.line.truncate(self.line.len() - c.len_utf8());
        for _ in 0..if c == '\t' { 1 } else { width(c) } {
            self.echo(b"\x08 \x08");
        }
    }
}
