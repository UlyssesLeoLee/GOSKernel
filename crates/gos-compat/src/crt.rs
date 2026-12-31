//! The C runtime: what programs import from `msvcrt.dll` or the universal CRT.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::files::{self, FileError, Host, Object, OpenMode, Stat};
use crate::format::{self, Args, Found};
use crate::kernel32;
use crate::mem::Space;
use crate::screen::ICANON;
use crate::win::*;
use crate::world::Process;

/// Offsets in the data block.
pub const STREAMS: u64 = 0x100;
pub const CTYPE: u64 = 0x1800;
const TIME: u64 = 0x1000;
const TIME_TEXT: u64 = 0x1040;
const ERROR_TEXT: u64 = 0x1100;
const LOCALE: u64 = 0x1400;
const LOCALE_TEXT: u64 = 0x14C0;
const TOKEN: u64 = 0x1500;
/// Size of `FILE`, and where the descriptor is in it.
const STREAM: u64 = 48;
const STREAM_FD: u64 = 28;
const MOST_STREAMS: u64 = 64;

const EOF: u64 = 0xFFFF_FFFF;
const MINUS_ONE: u64 = u64::MAX;

const ENOENT: u32 = 2;
const EBADF: u32 = 9;
const ENOMEM: u32 = 12;
const EACCES: u32 = 13;
const EEXIST: u32 = 17;
const EINVAL: u32 = 22;
const EMFILE: u32 = 24;
const ENOSPC: u32 = 28;
const EPIPE: u32 = 32;
const ERANGE: u32 = 34;

/// Buffers of an open `FILE`.
#[derive(Default)]
pub struct Stream {
    fd: i32,
    out: Vec<u8>,
    input: VecDeque<u8>,
    eof: bool,
    error: bool,
    text: bool,
}

pub fn prepare<S: Space>(p: &mut Process<S>) -> Option<()> {
    for fd in 0..3 {
        let at = DATA + STREAMS + STREAM * fd as u64;
        p.mem.put_u32(at + STREAM_FD, fd as u32).ok()?;
        p.win.streams.insert(at, Stream { fd, text: true, ..Stream::default() });
    }
    let mut table = vec![0u8; 2];
    for c in 0..=255u8 {
        table.extend(if c < 128 { character_type(c.into()) } else { 0 }.to_le_bytes());
    }
    p.mem.write(DATA + CTYPE, &table).ok()?;
    // `lconv`: a point, and nothing for all the rest.
    p.mem.write(DATA + LOCALE_TEXT, b".\0").ok()?;
    p.mem.put_u64(DATA + LOCALE, DATA + LOCALE_TEXT).ok()?;
    for i in 1..10 {
        p.mem.put_u64(DATA + LOCALE + 8 * i, DATA + LOCALE_TEXT + 1).ok()?;
    }
    p.mem.write(DATA + LOCALE + 80, &[127; 8]).ok()?;
    Some(())
}

fn error_text(code: u32) -> &'static str {
    match code {
        0 => "No error",
        1 => "Operation not permitted",
        ENOENT => "No such file or directory",
        EBADF => "Bad file descriptor",
        ENOMEM => "Not enough space",
        EACCES => "Permission denied",
        EEXIST => "File exists",
        20 => "Not a directory",
        21 => "Is a directory",
        EINVAL => "Invalid argument",
        EMFILE => "Too many open files",
        27 => "File too large",
        ENOSPC => "No space left on device",
        EPIPE => "Broken pipe",
        ERANGE => "Result too large",
        41 => "Directory not empty",
        _ => "Unknown error",
    }
}

apis! { c, name;
    // ── Start and end ────────────────────────────────────────────────────
    "__getmainargs" | "__wgetmainargs" => {
        let wide = name == "__wgetmainargs";
        let (argc, argv, env) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let mem = c.mem()?;
        let count = mem.u32(variable("__argc"))?;
        let args = mem.u64(variable(if wide { "__wargv" } else { "__argv" }))?;
        let list = mem.u64(variable(if wide { "_wenviron" } else { "_environ" }))?;
        mem.put_u32(argc, count)?;
        mem.put_u64(argv, args)?;
        mem.put_u64(env, list)?;
        0
    },
    "__set_app_type" | "_set_app_type" | "__setusermatherr" | "_configure_narrow_argv" | "_configure_wide_argv"
    | "_initialize_narrow_environment" | "_initialize_wide_environment" | "_configthreadlocale" | "_set_new_mode"
    | "_set_new_handler" | "_lock" | "_unlock" | "_lock_file" | "_unlock_file" | "_cexit" | "_c_exit" | "_tzset"
    | "_set_invalid_parameter_handler" | "_set_thread_local_invalid_parameter_handler" | "_CrtSetReportMode"
    | "_set_abort_behavior" | "_set_error_mode" | "_set_printf_count_output" | "__security_init_cookie" | "_setmaxstdio"
    | "_get_startup_thread_locale_mode" | "_register_thread_local_exe_atexit_callback" | "_set_controlfp"
    | "_fpreset" | "_invalid_parameter_noinfo" | "__std_type_info_destroy_list" | "_set_se_translator" | "_heapchk"
    | "_chkstk" | "__chkstk" | "_heapmin" => 0,
    "_crt_debugger_hook" | "_except_handler3" => 0,
    "_seh_filter_exe" | "_seh_filter_dll" | "_XcptFilter" => 0,
    "_get_initial_narrow_environment" => c.mem()?.u64(variable("_environ"))?,
    "_get_initial_wide_environment" => c.mem()?.u64(variable("_wenviron"))?,
    "_get_narrow_winmain_command_line" => c.state()?.command.0,
    "_get_wide_winmain_command_line" => c.state()?.command.1,
    "__p__fmode" | "__p__commode" | "__p___argc" | "__p___argv" | "__p___wargv" | "__p__environ" | "__p__wenviron" | "__p__acmdln"
    | "__p__wcmdln" | "__p___initenv" | "__p__pgmptr" | "__p__iob" => {
        variable(&name[4..])
    },
    "_set_fmode" => 0,
    "_get_fmode" => {
        let at = c.a(0)?;
        c.mem()?.put_u32(at, 0x4000)?;
        0
    },
    "_initterm" | "_initterm_e" => {
        let (mut at, end) = (c.a(0)?, c.a(1)?);
        let mut queue = VecDeque::new();
        while at < end && queue.len() < 1 << 16 {
            let f = c.mem()?.u64(at)?;
            if f != 0 {
                queue.push_back((f, [0; 3]));
            }
            at += 8;
        }
        c.enter_all(queue, name == "_initterm_e", Then::Return(0))?
    },
    "_onexit" | "atexit" | "_crt_atexit" | "at_quick_exit" => {
        let f = c.a(0)?;
        c.state()?.at_exit.push(f);
        if name == "_onexit" { f } else { 0 }
    },
    "_initialize_onexit_table" | "_execute_onexit_table" => 0,
    "_register_onexit_function" => {
        let f = c.a(1)?;
        c.state()?.at_exit.push(f);
        0
    },
    "exit" => {
        let code = c.int(0)?;
        c.exit_process(code)?
    },
    "_exit" | "_Exit" | "quick_exit" => {
        let code = c.int(0)?;
        c.state()?.at_exit.clear();
        c.exit_process(code)?
    },
    "abort" | "terminate" | "_purecall" => {
        c.kill("程序调用了 abort()", 3);
        return Err(Stop::Kept);
    },
    "_amsg_exit" => {
        c.kill("C 运行库启动失败", 255);
        return Err(Stop::Kept);
    },
    "_assert" | "_wassert" => {
        let wide = name == "_wassert";
        let texts = [c.either(if wide { "W" } else { "" }, 0)?, c.either(if wide { "W" } else { "" }, 1)?];
        let line = c.int(2)?;
        c.kill(&format!("断言失败：{}（{} 第 {line} 行）", texts[0], texts[1]), 3);
        return Err(Stop::Kept);
    },
    "signal" => 0,
    "raise" => {
        let code = c.int(0)?;
        c.kill(&format!("程序对自己发出信号 {code}"), 3);
        return Err(Stop::Kept);
    },
    "_errno" => DATA,
    "__doserrno" => DATA + 8,
    "_set_errno" | "_set_doserrno" => {
        let v = c.int(0)?;
        set_errno(c, v)?;
        0
    },
    "_get_errno" => {
        let at = c.a(0)?;
        let v = c.mem()?.u32(DATA)?;
        c.mem()?.put_u32(at, v)?;
        0
    },
    "_beginthreadex" => {
        let (stack, function, arg, flags, id) = (c.a(1)?, c.a(2)?, c.a(3)?, c.int(4)?, c.a(5)?);
        let (h, tid) = c.create_thread(function, arg, stack, flags & 4 != 0)?;
        if id != 0 {
            c.mem()?.put_u32(id, tid)?;
        }
        h
    },
    "_beginthread" => {
        let (function, stack, arg) = (c.a(0)?, c.a(1)?, c.a(2)?);
        c.create_thread(function, arg, stack, false)?.0
    },
    "_endthreadex" | "_endthread" => {
        let code = if name == "_endthread" { 0 } else { c.int(0)? };
        c.exit_thread(code)?
    },
    "__C_specific_handler_noexcept" => 1,
    "system" => {
        if c.a(0)? == 0 { 0 } else { return errno(c, ENOENT, EOF) }
    },

    // ── Memory ───────────────────────────────────────────────────────────
    "malloc" | "_malloc_base" => {
        let size = c.a(0)?;
        allocate(c, size)?
    },
    "calloc" | "_calloc_base" => {
        let size = c.a(0)?.checked_mul(c.a(1)?);
        allocate(c, size.unwrap_or(MINUS_ONE))?
    },
    "realloc" | "_realloc_base" | "_recalloc" => {
        let (at, mut size) = (c.a(0)?, c.a(1)?);
        if name == "_recalloc" {
            size = size.saturating_mul(c.a(2)?);
        }
        if at == 0 {
            return allocate(c, size).map(Some);
        }
        if size == 0 {
            kernel32::free(c, at)?;
            return Ok(Some(0));
        }
        let p = c.p()?;
        let old = Heap::size(&mut p.mem, at).unwrap_or(size);
        match p.win.heap.realloc(&mut p.mem, at, size) {
            Some(new) => {
                if name == "_recalloc" && size > old {
                    p.mem.fill(new + old, size - old, 0)?;
                }
                new
            }
            None => return errno(c, ENOMEM, 0),
        }
    },
    "free" | "_free_base" => {
        let at = c.a(0)?;
        match kernel32::free(c, at) {
            Err(Stop::Error(..)) => {
                c.kill("程序释放了无效或已释放的内存", 0xC000_0374);
                return Err(Stop::Kept);
            }
            other => other.map(|_| 0)?,
        }
    },
    "_msize" => {
        let at = c.a(0)?;
        Heap::size(c.mem()?, at).unwrap_or(MINUS_ONE)
    },
    "_aligned_malloc" => {
        let (size, align) = (c.a(0)?, c.a(1)?.max(16));
        if !align.is_power_of_two() || align > 1 << 20 {
            return errno(c, EINVAL, 0);
        }
        aligned(c, size, align)?
    },
    "_aligned_free" => {
        let at = c.a(0)?;
        if at != 0 {
            let block = c.mem()?.u64(at - 8)?;
            kernel32::free(c, block)?;
        }
        0
    },
    "_aligned_realloc" => {
        let (at, size, align) = (c.a(0)?, c.a(1)?, c.a(2)?.max(16));
        let new = aligned(c, size, align)?;
        if at != 0 && new != 0 {
            let block = c.mem()?.u64(at - 8)?;
            let old = Heap::size(c.mem()?, block).unwrap_or(0).saturating_sub(at - block);
            copy(c.mem()?, new, at, old.min(size))?;
            kernel32::free(c, block)?;
        }
        new
    },
    "memcpy" | "memmove" | "wmemcpy" => {
        let (to, from, len) = (c.a(0)?, c.a(1)?, c.a(2)?);
        copy(c.mem()?, to, from, if name == "wmemcpy" { 2 * len } else { len })?;
        to
    },
    "memcpy_s" | "memmove_s" => {
        let (to, room, from, len) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        if len > room {
            return Ok(Some(ERANGE.into()));
        }
        copy(c.mem()?, to, from, len)?;
        0
    },
    "memset" => {
        let (to, byte, len) = (c.a(0)?, c.a(1)?, c.a(2)?);
        c.mem()?.fill(to, len, byte as u8)?;
        to
    },
    "memcmp" => {
        let (a, b, len) = (c.a(0)?, c.a(1)?, c.a(2)?);
        order(c.mem()?.bytes(a, len)?.cmp(&c.mem()?.bytes(b, len)?))
    },
    "memchr" => {
        let (at, byte, len) = (c.a(0)?, c.a(1)? as u8, c.a(2)?);
        let mut i = 0;
        loop {
            if i >= len {
                break 0;
            }
            // Not all of it has to be readable.
            let part = (len - i).min(crate::PAGE - (at + i) % crate::PAGE);
            if let Some(k) = c.mem()?.bytes(at + i, part)?.iter().position(|&b| b == byte) {
                break at + i + k as u64;
            }
            i += part;
        }
    },

    // ── Narrow text ──────────────────────────────────────────────────────
    "strlen" => c.a(0).and_then(|at| Ok(c.mem()?.cstr(at)?.len() as u64))?,
    "strnlen" => {
        let (at, most) = (c.a(0)?, c.a(1)?);
        bounded(c, at, most)?.len() as u64
    },
    "strcmp" | "strcoll" | "_stricmp" | "_strcmpi" | "_stricoll" => {
        let (a, b) = pair(c, None, name.contains("cmpi") || name.contains("ic"))?;
        order(a.cmp(&b))
    },
    "strncmp" | "_strnicmp" | "_strncoll" => {
        let n = c.a(2)?;
        let (a, b) = pair(c, Some(n), name == "_strnicmp")?;
        order(a.cmp(&b))
    },
    "strcpy" | "strcat" => {
        let (to, from) = (c.a(0)?, c.a(1)?);
        let mut text = c.mem()?.cstr(from)?;
        text.push(0);
        let skip = if name == "strcat" { c.mem()?.cstr(to)?.len() as u64 } else { 0 };
        c.mem()?.write(to + skip, &text)?;
        to
    },
    "strcpy_s" | "strcat_s" => {
        let (to, room, from) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let mut text = c.mem()?.cstr(from)?;
        text.push(0);
        let skip = if name == "strcat_s" { c.mem()?.cstr(to)?.len() as u64 } else { 0 };
        if skip + text.len() as u64 > room {
            return Ok(Some(ERANGE.into()));
        }
        c.mem()?.write(to + skip, &text)?;
        0
    },
    "strncpy" => {
        let (to, from, n) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let text = bounded(c, from, n)?;
        c.mem()?.fill(to + text.len() as u64, n - text.len() as u64, 0)?;
        c.mem()?.write(to, &text)?;
        to
    },
    "strncpy_s" => {
        let (to, room, from, n) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let mut text = bounded(c, from, n.min(room))?;
        if text.len() as u64 >= room {
            text.truncate(room.saturating_sub(1) as usize);
        }
        text.push(0);
        c.mem()?.write(to, &text)?;
        0
    },
    "strncat" => {
        let (to, from, n) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let mut text = bounded(c, from, n)?;
        text.push(0);
        let skip = c.mem()?.cstr(to)?.len() as u64;
        c.mem()?.write(to + skip, &text)?;
        to
    },
    "strchr" | "strrchr" => {
        let (at, byte) = (c.a(0)?, c.a(1)? as u8);
        let mut text = c.mem()?.cstr(at)?;
        text.push(0);
        let found = if name == "strchr" { text.iter().position(|&b| b == byte) } else { text.iter().rposition(|&b| b == byte) };
        found.map_or(0, |i| at + i as u64)
    },
    "strstr" => {
        let (at, what) = (c.a(0)?, c.a(1)?);
        let (text, what) = (c.mem()?.cstr(at)?, c.mem()?.cstr(what)?);
        find(&text, &what).map_or(0, |i| at + i as u64)
    },
    "strspn" | "strcspn" | "strpbrk" => {
        let (at, set) = (c.a(0)?, c.a(1)?);
        let (text, set) = (c.mem()?.cstr(at)?, c.mem()?.cstr(set)?);
        let n = text.iter().position(|b| set.contains(b) != (name == "strspn"));
        match (name, n) {
            ("strpbrk", None) => 0,
            ("strpbrk", Some(i)) => at + i as u64,
            (_, n) => n.unwrap_or(text.len()) as u64,
        }
    },
    "strtok" | "strtok_s" => {
        let (at, set) = (c.a(0)?, c.a(1)?);
        let state = if name == "strtok" { DATA + TOKEN } else { c.a(2)? };
        let at = if at == 0 { c.mem()?.u64(state)? } else { at };
        if at == 0 {
            return Ok(Some(0));
        }
        let (text, set) = (c.mem()?.cstr(at)?, c.mem()?.cstr(set)?);
        let start = text.iter().position(|b| !set.contains(b)).unwrap_or(text.len());
        let len = text[start..].iter().position(|b| set.contains(b));
        let next = match len {
            Some(len) => {
                let end = at + (start + len) as u64;
                c.mem()?.write(end, &[0])?;
                end + 1
            }
            None => 0,
        };
        c.mem()?.put_u64(state, next)?;
        if start == text.len() { 0 } else { at + start as u64 }
    },
    "_strdup" | "strdup" => {
        let at = c.a(0)?;
        let text = c.mem()?.cstr(at)?;
        c.p()?.place(&text).unwrap_or(0)
    },
    "_strlwr" | "_strupr" => {
        let at = c.a(0)?;
        let mut text = c.mem()?.cstr(at)?;
        if name == "_strlwr" { text.make_ascii_lowercase() } else { text.make_ascii_uppercase() }
        c.mem()?.write(at, &text)?;
        at
    },
    "strerror" | "strerror_s" => {
        let (at, code) = if name == "strerror" { (DATA + ERROR_TEXT, c.int(0)?) } else { (c.a(0)?, c.int(2)?) };
        c.mem()?.write(at, format!("{}\0", error_text(code)).as_bytes())?;
        if name == "strerror" { at } else { 0 }
    },

    // ── Wide text ────────────────────────────────────────────────────────
    "wcslen" => c.a(0).and_then(|at| Ok(c.mem()?.wide(at)?.len() as u64))?,
    "wcsnlen" => {
        let (at, most) = (c.a(0)?, c.a(1)?);
        wide_bounded(c, at, most)?.len() as u64
    },
    "wcscmp" | "_wcsicmp" | "wcsncmp" | "_wcsnicmp" | "wcscoll" => {
        let most = if name.contains('n') { c.a(2)? } else { MINUS_ONE };
        let (a, b) = (c.a(0)?, c.a(1)?);
        let (mut a, mut b) = (wide_bounded(c, a, most)?, wide_bounded(c, b, most)?);
        if name.contains('i') {
            for u in a.iter_mut().chain(&mut b) {
                *u = change_case(*u, false, true);
            }
        }
        order(a.cmp(&b))
    },
    "wcscpy" | "wcscat" | "wcsncpy" | "wcsncat" => {
        let (to, from) = (c.a(0)?, c.a(1)?);
        let most = if name.contains('n') { c.a(2)? } else { MINUS_ONE };
        let mut text = wide_bounded(c, from, most)?;
        if name == "wcsncpy" {
            text.resize(most as usize, 0);
        } else {
            text.push(0);
        }
        let skip = if name.ends_with("cat") { c.mem()?.wide(to)?.len() as u64 } else { 0 };
        put_units(c, to + 2 * skip, &text)?;
        to
    },
    "wcscpy_s" | "wcscat_s" => {
        let (to, room, from) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let mut text = c.mem()?.wide(from)?;
        text.push(0);
        let skip = if name == "wcscat_s" { c.mem()?.wide(to)?.len() as u64 } else { 0 };
        if skip + text.len() as u64 > room {
            return Ok(Some(ERANGE.into()));
        }
        put_units(c, to + 2 * skip, &text)?;
        0
    },
    "wcschr" | "wcsrchr" => {
        let (at, unit) = (c.a(0)?, c.a(1)? as u16);
        let mut text = c.mem()?.wide(at)?;
        text.push(0);
        let found = if name == "wcschr" { text.iter().position(|&u| u == unit) } else { text.iter().rposition(|&u| u == unit) };
        found.map_or(0, |i| at + 2 * i as u64)
    },
    "wcsstr" => {
        let (at, what) = (c.a(0)?, c.a(1)?);
        let (text, what) = (c.mem()?.wide(at)?, c.mem()?.wide(what)?);
        find(&text, &what).map_or(0, |i| at + 2 * i as u64)
    },
    "_wcsdup" => {
        let text = c.wide(0)?;
        c.p()?.place_wide(&text).unwrap_or(0)
    },
    "mbstowcs" | "wcstombs" => {
        let (to, from, room) = (c.a(0)?, c.a(1)?, c.a(2)?);
        let widen = name == "mbstowcs";
        let (bytes, unit): (Vec<u8>, usize) = if widen {
            (c.mem()?.string(from)?.encode_utf16().flat_map(u16::to_le_bytes).collect(), 2)
        } else {
            (c.mem()?.wide_string(from)?.into_bytes(), 1)
        };
        let len = bytes.len() / unit;
        if to != 0 {
            let n = len.min(room as usize);
            c.mem()?.write(to, &bytes[..n * unit])?;
            if n < room as usize {
                c.mem()?.write(to + (n * unit) as u64, &[0; 2][..unit])?;
            }
            n as u64
        } else {
            len as u64
        }
    },
    "mbrtowc" | "mbtowc" => {
        let (to, from, n) = (c.a(0)?, c.a(1)?, c.a(2)?.min(4));
        if from == 0 || n == 0 {
            return Ok(Some(0));
        }
        let first = c.mem()?.u8(from)?;
        let len = [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 3, 4][usize::from(first >> 4)];
        if len > n {
            return Ok(Some(if name == "mbtowc" { EOF } else { MINUS_ONE - 1 }));
        }
        let bytes = c.mem()?.bytes(from, len)?;
        let unit = String::from_utf8_lossy(&bytes).encode_utf16().next().unwrap_or(0);
        if to != 0 {
            c.mem()?.put_u16(to, unit)?;
        }
        if unit == 0 { 0 } else { len }
    },
    "wcrtomb" | "wctomb" => {
        let (to, unit) = (c.a(0)?, c.a(1)? as u16);
        if to == 0 {
            return Ok(Some(1));
        }
        let mut utf8 = [0; 4];
        let text = char::from_u32(unit.into()).unwrap_or('?').encode_utf8(&mut utf8);
        c.mem()?.write(to, text.as_bytes())?;
        text.len() as u64
    },
    "btowc" => match c.int(0)? {
        v if v < 128 => v.into(),
        _ => 0xFFFF,
    },

    // ── Characters and numbers ───────────────────────────────────────────
    "isalpha" | "iswalpha" => class(c, |c| c.is_alphabetic())?,
    "isdigit" | "iswdigit" => class(c, |c| c.is_ascii_digit())?,
    "isalnum" | "iswalnum" => class(c, |c| c.is_alphanumeric())?,
    "isspace" | "iswspace" => class(c, |c| c.is_whitespace() || c == '\x0B')?,
    "isupper" | "iswupper" => class(c, |c| c.is_uppercase())?,
    "islower" | "iswlower" => class(c, |c| c.is_lowercase())?,
    "ispunct" | "iswpunct" => class(c, |c| c.is_ascii_punctuation())?,
    "isprint" | "iswprint" => class(c, |c| !c.is_control())?,
    "isgraph" | "iswgraph" => class(c, |c| !c.is_control() && !c.is_whitespace())?,
    "iscntrl" | "iswcntrl" => class(c, |c| c.is_control())?,
    "isxdigit" | "iswxdigit" => class(c, |c| c.is_ascii_hexdigit())?,
    "iswctype" | "_isctype" => {
        let (v, mask) = (c.int(0)?, c.int(1)?);
        (character_type(char::from_u32(v).unwrap_or('\0')) as u32 & mask).into()
    },
    "toupper" | "tolower" | "towupper" | "towlower" | "_toupper" | "_tolower" => {
        let v = c.int(0)?;
        let wide = name.starts_with("tow");
        if v < 128 || wide && v < 0xFFFF { change_case(v as u16, name.ends_with("upper"), name.ends_with("lower")).into() } else { v.into() }
    },
    "abs" | "labs" => (c.int(0)? as i32).unsigned_abs().into(),
    "llabs" | "_abs64" | "imaxabs" => (c.a(0)? as i64).unsigned_abs(),
    "div" | "ldiv" => {
        let (a, b) = (c.int(0)? as i32, c.int(1)? as i32);
        let (q, r) = (a.checked_div(b).unwrap_or(0), a.checked_rem(b).unwrap_or(0));
        u64::from(q as u32) | u64::from(r as u32) << 32
    },
    "atoi" | "atol" | "atoll" | "_atoi64" | "_wtoi" | "_wtol" | "_wtoi64" => {
        let text = if name.starts_with("_w") { c.wide(0)?.into_bytes() } else { c.text(0)?.into_bytes() };
        format::parse_int(text.trim_ascii_start(), 10).0
    },
    "strtol" | "strtoul" | "strtoll" | "strtoull" | "_strtoi64" | "_strtoui64" | "strtoimax" | "strtoumax" | "wcstol" | "wcstoul"
    | "wcstoll" | "wcstoull" | "_wcstoi64" | "_wcstoui64" => {
        let wide = name.contains("wcs");
        let (at, end, radix) = (c.a(0)?, c.a(1)?, c.int(2)?);
        let text = if wide { c.wide(0)?.into_bytes() } else { c.mem()?.cstr(at)? };
        let start = text.len() - text.trim_ascii_start().len();
        let (v, used) = format::parse_int(&text[start..], radix);
        if end != 0 {
            let n = if used == 0 { 0 } else { start + used } as u64;
            c.mem()?.put_u64(end, at + if wide { 2 * n } else { n })?;
        }
        let unsigned = name.contains("tou");
        let long = name.contains("ll") || name.contains("64") || name.contains("max");
        let kept = match (long, unsigned) {
            (true, _) => v,
            (false, true) if v >> 32 != 0 && (v as i64) > 0 => 0xFFFF_FFFF,
            (false, false) => (v as i64).clamp(i32::MIN.into(), i32::MAX.into()) as u64 & 0xFFFF_FFFF,
            (false, true) => v & 0xFFFF_FFFF,
        };
        if !long && kept != v & 0xFFFF_FFFF || !long && !unsigned && (v as i64) != i64::from(kept as i32) {
            set_errno(c, ERANGE)?;
        }
        kept
    },
    "atof" | "_wtof" => {
        let text = if name == "_wtof" { c.wide(0)? } else { c.text(0)? };
        c.give_float(format::parse_float(text.trim_start().as_bytes()).0)?
    },
    "strtod" | "wcstod" | "strtof" | "wcstof" => {
        let wide = name.starts_with('w');
        let (at, end) = (c.a(0)?, c.a(1)?);
        let text = if wide { c.wide(0)?.into_bytes() } else { c.mem()?.cstr(at)? };
        let start = text.len() - text.trim_ascii_start().len();
        let (v, used) = format::parse_float(&text[start..]);
        if end != 0 {
            let n = if used == 0 { 0 } else { start + used } as u64;
            c.mem()?.put_u64(end, at + if wide { 2 * n } else { n })?;
        }
        if name.ends_with('f') {
            c.regs()?.set_xmm(0, (v as f32).to_bits().into());
            0
        } else {
            c.give_float(v)?
        }
    },
    "_itoa" | "_ltoa" | "_ultoa" | "_i64toa" | "_ui64toa" | "_itoa_s" | "_itow" | "_ltow" | "_i64tow" | "_ui64tow" => {
        let secure = name.ends_with("_s");
        let (v, to, radix) = (c.a(0)?, c.a(1)?, c.int(if secure { 3 } else { 2 })?.clamp(2, 36));
        let signed = !name.contains('u') && radix == 10;
        let v = match (name.contains("64"), signed) {
            (true, _) => v,
            (_, true) => i64::from(v as i32) as u64,
            _ => v & 0xFFFF_FFFF,
        };
        let negative = signed && (v as i64) < 0;
        let mut rest = if negative { v.wrapping_neg() } else { v };
        let mut text = Vec::new();
        loop {
            text.push(char::from_digit((rest % u64::from(radix)) as u32, radix).unwrap_or('0'));
            rest /= u64::from(radix);
            if rest == 0 {
                break;
            }
        }
        text.extend(negative.then_some('-'));
        let text: String = text.into_iter().rev().collect();
        if name.contains("tow") {
            c.put_wide(to, &text)?;
        } else {
            c.mem()?.write(to, format!("{text}\0").as_bytes())?;
        }
        if secure { 0 } else { to }
    },
    "rand" => {
        let state = c.state()?;
        state.random = state.random.wrapping_mul(214_013).wrapping_add(2_531_011);
        (state.random >> 16 & 0x7FFF).into()
    },
    "srand" => {
        c.state()?.random = c.int(0)?;
        0
    },
    "rand_s" => {
        let (at, v) = (c.a(0)?, c.h.random());
        c.mem()?.put_u32(at, v as u32)?;
        0
    },
    "qsort" | "bsearch" => {
        let search = name == "bsearch";
        let i = u64::from(search);
        let (base, count, size, compare) = (c.a(i)?, c.a(i + 1)?, c.a(i + 2)?, c.a(i + 3)?);
        if count > 1 << 24 || size == 0 || size > 1 << 20 {
            return errno(c, EINVAL, 0);
        }
        let count = count as u32;
        let sort = Sort { base, size, compare, order: Vec::new(), next: 0, low: 0, high: 0, key: search.then_some(c.a(0)?), count };
        next_compare(c, sort)?
    },

    // ── Mathematics ──────────────────────────────────────────────────────
    "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh" | "exp" | "exp2"
    | "expm1" | "log" | "log2" | "log10" | "log1p" | "sqrt" | "cbrt" | "floor" | "ceil" | "round" | "trunc" | "rint" | "nearbyint"
    | "fabs" | "erf" | "erfc" | "tgamma" | "lgamma" => {
        let v = c.float(0)?;
        c.give_float(math(name, v))?
    },
    "sinf" | "cosf" | "tanf" | "asinf" | "acosf" | "atanf" | "sinhf" | "coshf" | "tanhf" | "expf" | "exp2f" | "logf" | "log2f"
    | "log10f" | "sqrtf" | "cbrtf" | "floorf" | "ceilf" | "roundf" | "truncf" | "rintf" | "nearbyintf" | "fabsf" => {
        let v = f32::from_bits(c.regs()?.xmm(0) as u32);
        let v = math(&name[..name.len() - 1], v.into()) as f32;
        c.regs()?.set_xmm(0, v.to_bits().into());
        0
    },
    "pow" | "atan2" | "fmod" | "hypot" | "_hypot" | "fmin" | "fmax" | "copysign" | "_copysign" | "remainder" | "fdim" | "nextafter"
    | "_nextafter" => {
        let (a, b) = (c.float(0)?, c.float(1)?);
        c.give_float(math2(name, a, b))?
    },
    "powf" | "atan2f" | "fmodf" | "hypotf" | "_hypotf" | "fminf" | "fmaxf" | "copysignf" => {
        let r = c.regs()?;
        let (a, b) = (f32::from_bits(r.xmm(0) as u32), f32::from_bits(r.xmm(1) as u32));
        let v = math2(&name[..name.len() - 1], a.into(), b.into()) as f32;
        c.regs()?.set_xmm(0, v.to_bits().into());
        0
    },
    "fma" => {
        let (x, y, z) = (c.float(0)?, c.float(1)?, c.float(2)?);
        c.give_float(libm::fma(x, y, z))?
    },
    "ldexp" | "scalbn" | "_scalb" => {
        let (v, n) = (c.float(0)?, c.int(1)? as i32);
        c.give_float(libm::ldexp(v, n))?
    },
    "frexp" => {
        let (v, at) = (c.float(0)?, c.a(1)?);
        let (v, n) = libm::frexp(v);
        c.mem()?.put_u32(at, n as u32)?;
        c.give_float(v)?
    },
    "modf" => {
        let (v, at) = (c.float(0)?, c.a(1)?);
        let (fraction, whole) = libm::modf(v);
        c.mem()?.put_u64(at, whole.to_bits())?;
        c.give_float(fraction)?
    },
    "lround" | "lrint" | "llround" | "llrint" => {
        let v = c.float(0)?;
        (if name.ends_with("round") { libm::round(v) } else { libm::rint(v) }) as i64 as u64
    },
    "_isnan" => c.float(0)?.is_nan().into(),
    "_finite" => c.float(0)?.is_finite().into(),
    "_fpclass" | "_dclass" | "_fdclass" => {
        let v = if name == "_fdclass" { f32::from_bits(c.regs()?.xmm(0) as u32).into() } else { c.float(0)? };
        match (name, v.classify()) {
            ("_fpclass", _) => if v.is_nan() { 2 } else if v.is_infinite() { if v < 0.0 { 4 } else { 512 } } else if v < 0.0 { 8 } else if v == 0.0 { 64 } else { 256 },
            (_, core::num::FpCategory::Nan) => 2,
            (_, core::num::FpCategory::Infinite) => 1,
            (_, core::num::FpCategory::Zero) => 0,
            (_, core::num::FpCategory::Subnormal) => 0xFFFE,
            (_, core::num::FpCategory::Normal) => 0xFFFF,
        }
    },
    "_controlfp" | "_control87" | "_clearfp" | "_statusfp" => 0x9001F,
    "_controlfp_s" => {
        let at = c.a(0)?;
        if at != 0 {
            c.mem()?.put_u32(at, 0x9001F)?;
        }
        0
    },

    // ── Printing and scanning ────────────────────────────────────────────
    "printf" | "wprintf" | "_cprintf" => {
        let text = print(c, name == "wprintf", 0, 1)?;
        put_out(c, DATA + STREAMS + STREAM, &text)?
    },
    "fprintf" | "fwprintf" | "fprintf_s" => {
        let text = print(c, name == "fwprintf", 1, 2)?;
        let stream = c.a(0)?;
        put_out(c, stream, &text)?
    },
    "vprintf" | "vwprintf" => {
        let list = c.a(1)?;
        let text = print_list(c, name == "vwprintf", 0, list)?;
        put_out(c, DATA + STREAMS + STREAM, &text)?
    },
    "vfprintf" | "vfwprintf" | "vfprintf_s" => {
        let list = c.a(2)?;
        let text = print_list(c, name == "vfwprintf", 1, list)?;
        let stream = c.a(0)?;
        put_out(c, stream, &text)?
    },
    "__stdio_common_vfprintf" | "__stdio_common_vfprintf_s" | "__stdio_common_vfwprintf" => {
        let (stream, list) = (c.a(1)?, c.a(4)?);
        let text = print_list(c, name.contains("vfw"), 2, list)?;
        put_out(c, stream, &text)?
    },
    "sprintf" => {
        let text = print(c, false, 1, 2)?;
        put_text(c, false, MINUS_ONE, &text, true)?
    },
    "sprintf_s" => {
        let (text, room) = (print(c, false, 2, 3)?, c.a(1)?);
        put_text(c, false, room, &text, true)?
    },
    "vsprintf" => {
        let list = c.a(2)?;
        let text = print_list(c, false, 1, list)?;
        put_text(c, false, MINUS_ONE, &text, true)?
    },
    "vsprintf_s" => {
        let (room, list) = (c.a(1)?, c.a(3)?);
        let text = print_list(c, false, 2, list)?;
        put_text(c, false, room, &text, true)?
    },
    "_snprintf" | "snprintf" | "_snwprintf" | "swprintf" | "_swprintf" => {
        let wide = name.contains('w');
        let (text, room) = (print(c, wide, 2, 3)?, c.a(1)?);
        put_text(c, wide, room, &text, name != "_snprintf" && name != "_snwprintf")?
    },
    "_vsnprintf" | "vsnprintf" | "_vsnwprintf" | "vswprintf" => {
        let wide = name.contains('w');
        let (room, list) = (c.a(1)?, c.a(3)?);
        let text = print_list(c, wide, 2, list)?;
        put_text(c, wide, room, &text, !name.starts_with('_'))?
    },
    "_vsnprintf_s" => {
        let (room, list) = (c.a(1)?, c.a(4)?);
        let mut text = print_list(c, false, 3, list)?;
        text.truncate(room.saturating_sub(1) as usize);
        put_text(c, false, room, &text, true)?
    },
    "_scprintf" => print(c, false, 0, 1)?.len() as u64,
    "_vscprintf" | "_vscwprintf" => {
        let list = c.a(1)?;
        print_list(c, name == "_vscwprintf", 0, list)?.len() as u64
    },
    "__stdio_common_vsprintf" | "__stdio_common_vsprintf_s" | "__stdio_common_vswprintf" | "__stdio_common_vswprintf_s"
    | "__stdio_common_vsnprintf_s" => {
        let wide = name.contains("vsw");
        let count = name == "__stdio_common_vsnprintf_s";
        let (options, to, room, list) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(if count { 6 } else { 5 })?);
        let mut text = print_list(c, wide, if count { 4 } else { 3 }, list)?;
        if count {
            text.truncate(room.saturating_sub(1).min(c.a(3)?) as usize);
        }
        // Bit 1 asks for the length that C99 wants.
        put_text_at(c, wide, to, room, &text, options & 2 != 0 || name.ends_with("_s"))?
    },
    "sscanf" | "sscanf_s" => {
        let (text, spec) = (c.text(0)?, c.text(1)?);
        let (found, _, early) = format::scan(spec.as_bytes(), text.as_bytes());
        store(c, found, early, None, 2)?
    },
    "vsscanf" => {
        let (text, spec, list) = (c.text(0)?, c.text(1)?, c.a(2)?);
        let (found, _, early) = format::scan(spec.as_bytes(), text.as_bytes());
        store(c, found, early, Some(list), 0)?
    },
    "__stdio_common_vsscanf" => {
        let (text, spec, list) = (c.text(1)?, c.text(3)?, c.a(5)?);
        let (found, _, early) = format::scan(spec.as_bytes(), text.as_bytes());
        store(c, found, early, Some(list), 0)?
    },
    "scanf" | "scanf_s" => {
        let spec = c.text(0)?;
        scan_stream(c, DATA + STREAMS, &spec, None, 1)?
    },
    "fscanf" | "fscanf_s" => {
        let (stream, spec) = (c.a(0)?, c.text(1)?);
        scan_stream(c, stream, &spec, None, 2)?
    },
    "__stdio_common_vfscanf" => {
        let (stream, spec, list) = (c.a(1)?, c.text(2)?, c.a(4)?);
        scan_stream(c, stream, &spec, Some(list), 0)?
    },

    // ── Streams ──────────────────────────────────────────────────────────
    "__iob_func" => DATA + STREAMS,
    "__acrt_iob_func" => DATA + STREAMS + STREAM * c.a(0)?.min(2),
    "puts" | "_putws" | "_cputs" => {
        let mut text = if name == "_putws" { c.wide(0)?.into_bytes() } else { c.a(0).and_then(|at| Ok(c.mem()?.cstr(at)?))? };
        if name != "_cputs" {
            text.push(b'\n');
        }
        put_out(c, DATA + STREAMS + STREAM, &text)?;
        0
    },
    "fputs" | "fputws" => {
        let text = if name == "fputws" { c.wide(0)?.into_bytes() } else { c.a(0).and_then(|at| Ok(c.mem()?.cstr(at)?))? };
        let stream = c.a(1)?;
        put_out(c, stream, &text)?;
        0
    },
    "putchar" | "_putch" | "putwchar" => {
        let v = c.int(0)?;
        put_character(c, DATA + STREAMS + STREAM, v, name == "putwchar")?
    },
    "fputc" | "putc" | "_fputc_nolock" | "_putc_nolock" | "fputwc" | "putwc" => {
        let (v, stream) = (c.int(0)?, c.a(1)?);
        put_character(c, stream, v, name.contains("wc"))?
    },
    "fwrite" | "_fwrite_nolock" => {
        let (from, size, count, stream) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let len = size.checked_mul(count).filter(|&l| l <= 1 << 26).ok_or(Stop::Fault)?;
        if len == 0 {
            return Ok(Some(0));
        }
        let data = c.mem()?.bytes(from, len)?;
        if put_out(c, stream, &data)? == EOF { 0 } else { count }
    },
    "fread" | "_fread_nolock" => {
        let (to, size, count, stream) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let len = size.checked_mul(count).ok_or(Stop::Fault)?;
        if len == 0 {
            return Ok(Some(0));
        }
        let data = get_in(c, stream, len as usize, false)?;
        c.mem()?.write(to, &data)?;
        data.len() as u64 / size
    },
    "fgetc" | "getc" | "_getc_nolock" | "_fgetc_nolock" | "getchar" => {
        let stream = if name == "getchar" { DATA + STREAMS } else { c.a(0)? };
        get_in(c, stream, 1, false)?.first().map_or(EOF, |&b| b.into())
    },
    "ungetc" => {
        let (v, stream) = (c.int(0)?, c.a(1)?);
        if v == EOF as u32 {
            return Ok(Some(EOF));
        }
        let s = stream_of(c, stream)?;
        s.input.push_front(v as u8);
        s.eof = false;
        (v as u8).into()
    },
    "fgets" | "gets_s" | "gets" => {
        let (to, room) = (c.a(0)?, if name == "gets" { 1 << 16 } else { c.int(1)? });
        let stream = if name == "fgets" { c.a(2)? } else { DATA + STREAMS };
        if room < 2 {
            return Ok(Some(0));
        }
        let mut line = get_in(c, stream, room as usize - 1, true)?;
        if line.is_empty() {
            return Ok(Some(0));
        }
        if name != "fgets" && line.last() == Some(&b'\n') {
            line.pop();
        }
        line.push(0);
        c.mem()?.write(to, &line)?;
        to
    },
    "fgetws" => {
        let (to, room, stream) = (c.a(0)?, c.int(1)?, c.a(2)?);
        let line = get_in(c, stream, (room as usize).saturating_sub(1), true)?;
        if line.is_empty() {
            return Ok(Some(0));
        }
        c.put_wide(to, &String::from_utf8_lossy(&line))?;
        to
    },
    "fopen" | "_wfopen" | "fopen_s" | "_wfopen_s" | "_fsopen" | "_wfsopen" => {
        let secure = u64::from(name.ends_with("_s"));
        let wide = if name.starts_with("_w") { "W" } else { "" };
        let (path, mode) = (c.either(wide, secure)?, c.either(wide, secure + 1)?);
        let stream = open_stream(c, &path, &mode)?;
        if secure == 0 {
            return Ok(Some(stream));
        }
        let at = c.a(0)?;
        c.mem()?.put_u64(at, stream)?;
        if stream == 0 { c.mem()?.u32(DATA)?.into() } else { 0 }
    },
    "freopen" | "freopen_s" => {
        let secure = u64::from(name.ends_with("_s"));
        let (path, mode, stream) = (c.text(secure)?, c.text(secure + 1)?, c.a(secure + 2)?);
        flush(c, stream)?;
        let new = open_stream(c, &path, &mode)?;
        if new == 0 {
            return Ok(Some(if secure == 0 { 0 } else { EACCES.into() }));
        }
        // Put the new file under the old descriptor.
        let (new_fd, fd) = (stream_of(c, new)?.fd, stream_of(c, stream)?.fd);
        c.state()?.streams.remove(&new);
        if let Some(file) = c.p()?.fds.remove(&new_fd) {
            if let Some(old) = c.p()?.fds.insert(fd, file) {
                c.w.release(c.h, old.object)?;
            }
        }
        if secure == 0 { stream } else { 0 }
    },
    "_fdopen" | "fdopen" | "_wfdopen" => {
        let (fd, mode) = (c.int(0)? as i32, c.either(if name == "_wfdopen" { "W" } else { "" }, 1)?);
        new_stream(c, fd, !mode.contains('b'))?
    },
    "fclose" | "_fclose_nolock" => {
        let stream = c.a(0)?;
        let result = flush(c, stream)?;
        let fd = stream_of(c, stream)?.fd;
        c.state()?.streams.remove(&stream);
        match c.close(fd) {
            Ok(()) => result,
            Err(Stop::Error(..)) => return errno(c, ENOSPC, EOF),
            Err(e) => return Err(e),
        }
    },
    "fflush" | "_fflush_nolock" => {
        let stream = c.a(0)?;
        if stream == 0 { flush_all(c)? } else { flush(c, stream)? }
    },
    "_flushall" => flush_all(c)?,
    "fseek" | "_fseeki64" | "rewind" | "fsetpos" | "fgetpos" | "ftell" | "_ftelli64" => {
        let stream = c.a(0)?;
        flush(c, stream)?;
        let s = stream_of(c, stream)?;
        let (fd, ahead) = (s.fd, s.input.len() as u64);
        let Some(Object::File(file)) = c.p()?.fds.get(&fd).map(|f| f.object.clone()) else { return errno(c, 29, EOF) };
        let mut file = file.lock();
        let now = file.at.saturating_sub(ahead);
        let (by, from) = match name {
            "ftell" | "_ftelli64" => return Ok(Some(now)),
            "fgetpos" => {
                let at = c.a(1)?;
                c.mem()?.put_u64(at, now)?;
                return Ok(Some(0));
            }
            "fsetpos" => {
                let at = c.a(1)?;
                (c.mem()?.u64(at)? as i64, 0)
            }
            "rewind" => (0, 0),
            "fseek" => (i64::from(c.int(1)? as i32), c.int(2)?),
            _ => (c.a(1)? as i64, c.int(2)?),
        };
        let base = match from {
            0 => 0,
            1 => now,
            _ => files::size_of(&file),
        };
        let Some(at) = (base as i64).checked_add(by).filter(|&a| a >= 0) else { return errno(c, EINVAL, EOF) };
        file.at = at as u64;
        let s = stream_of(c, stream)?;
        s.input.clear();
        (s.eof, s.error) = (false, s.error && name != "rewind");
        0
    },
    "feof" | "ferror" | "clearerr" => {
        let stream = c.a(0)?;
        let s = stream_of(c, stream)?;
        match name {
            "feof" => s.eof.into(),
            "ferror" => s.error.into(),
            _ => {
                (s.eof, s.error) = (false, false);
                0
            }
        }
    },
    "_fileno" | "fileno" => {
        let stream = c.a(0)?;
        stream_of(c, stream)?.fd as u32 as u64
    },
    "setvbuf" | "setbuf" => 0,
    "perror" => {
        let code = c.mem()?.u32(DATA)?;
        let before = if c.a(0)? == 0 { String::new() } else { c.text(0)? + ": " };
        put_out(c, DATA + STREAMS + 2 * STREAM, format!("{before}{}\n", error_text(code)).as_bytes())?;
        0
    },

    // ── Descriptors and files ────────────────────────────────────────────
    "_open" | "open" | "_wopen" | "_sopen" | "_sopen_s" | "_wsopen_s" => {
        let secure = u64::from(name.ends_with("_s"));
        let (path, flags) = (c.either(if name.starts_with("_w") { "W" } else { "" }, secure)?, c.int(secure + 1)?);
        let mode = OpenMode {
            read: flags & 1 == 0,
            write: flags & 3 != 0,
            append: flags & 8 != 0,
            create: flags & 0x100 != 0,
            exclusive: flags & 0x400 != 0,
            truncate: flags & 0x200 != 0,
        };
        let opened = open(c, &path, mode)?;
        if secure == 0 {
            opened.map_or(EOF, |fd| fd as u64)
        } else {
            let at = c.a(0)?;
            c.mem()?.put_u32(at, opened.unwrap_or(-1) as u32)?;
            if opened.is_some() { 0 } else { c.mem()?.u32(DATA)?.into() }
        }
    },
    "_read" | "read" => {
        let (fd, to, len) = (c.int(0)? as i32, c.a(1)?, c.int(2)?);
        let Some(object) = c.p()?.fds.get(&fd).map(|f| f.object.clone()) else { return errno(c, EBADF, EOF) };
        let data = match kernel32::read(c, &object, len as usize, None) {
            Err(Stop::Error(BROKEN_PIPE, _)) => Vec::new(),
            data => data?,
        };
        c.mem()?.write(to, &data)?;
        data.len() as u64
    },
    "_write" | "write" => {
        let (fd, from, len) = (c.int(0)? as i32, c.a(1)?, c.int(2)?);
        let Some(object) = c.p()?.fds.get(&fd).map(|f| f.object.clone()) else { return errno(c, EBADF, EOF) };
        let data = c.mem()?.bytes(from, len.into())?;
        match kernel32::write(c, &object, &data, None) {
            Err(Stop::Error(..)) => return errno(c, ENOSPC, EOF),
            n => n? as u64,
        }
    },
    "_close" | "close" => {
        let fd = c.int(0)? as i32;
        match c.close(fd) {
            Err(Stop::Error(..)) => return errno(c, EBADF, EOF),
            other => other.map(|()| 0)?,
        }
    },
    "_lseek" | "_lseeki64" | "lseek" | "_telli64" => {
        let fd = c.int(0)? as i32;
        let (by, from) = match name {
            "_telli64" => (0, 1),
            "_lseeki64" => (c.a(1)? as i64, c.int(2)?),
            _ => (i64::from(c.int(1)? as i32), c.int(2)?),
        };
        let Some(Object::File(file)) = c.p()?.fds.get(&fd).map(|f| f.object.clone()) else { return errno(c, 29, MINUS_ONE) };
        let mut file = file.lock();
        let base = match from {
            0 => 0,
            1 => file.at,
            _ => files::size_of(&file),
        };
        let Some(at) = (base as i64).checked_add(by).filter(|&a| a >= 0) else { return errno(c, EINVAL, MINUS_ONE) };
        file.at = at as u64;
        file.at
    },
    "_dup" | "dup" | "_dup2" | "dup2" => {
        let from = c.int(0)? as i32;
        let Some(fd) = c.p()?.fds.get(&from).cloned() else { return errno(c, EBADF, EOF) };
        if name.ends_with('2') {
            let to = c.int(1)? as i32;
            if !(0..128).contains(&to) {
                return errno(c, EBADF, EOF);
            }
            if let Some(old) = c.p()?.fds.insert(to, fd) {
                c.w.release(c.h, old.object)?;
            }
            return Ok(Some(0));
        }
        let new = c.w.install(c.pid, fd, 3);
        new.map_or(EOF, |n| n as u64)
    },
    "_pipe" => {
        let at = c.a(0)?;
        let (reader, writer) = files::pipe();
        let (r, w) = (fd_of(c.install(Object::Reader(reader))?), fd_of(c.install(Object::Writer(writer))?));
        c.mem()?.put_u32(at, r as u32)?;
        c.mem()?.put_u32(at + 4, w as u32)?;
        0
    },
    "_isatty" | "isatty" => {
        let fd = c.int(0)? as i32;
        c.p()?.fds.get(&fd).is_some_and(|f| matches!(f.object, Object::Terminal | Object::Null)).into()
    },
    "_setmode" | "setmode" => {
        let (fd, mode) = (c.int(0)? as i32, c.int(1)?);
        let mut before = true;
        for s in c.state()?.streams.values_mut().filter(|s| s.fd == fd) {
            before = core::mem::replace(&mut s.text, mode & 0x8000 == 0);
        }
        if before { 0x4000 } else { 0x8000 }
    },
    "_get_osfhandle" => {
        let fd = c.int(0)? as i32;
        if c.p()?.fds.contains_key(&fd) { handle(fd) } else { MINUS_ONE }
    },
    "_open_osfhandle" => {
        let h = c.a(0)?;
        c.object(h)?;
        fd_of(h) as u32 as u64
    },
    "_access" | "access" | "_waccess" | "_access_s" => {
        let path = c.either(if name == "_waccess" { "W" } else { "" }, 0)?;
        match stat(c, &path)? {
            Some(_) => 0,
            None => return errno(c, ENOENT, if name == "_access_s" { ENOENT.into() } else { EOF }),
        }
    },
    "remove" | "_unlink" | "unlink" | "_wremove" | "_wunlink" | "_rmdir" | "rmdir" | "_wrmdir" | "_mkdir" | "mkdir" | "_wmkdir"
    | "_chdir" | "chdir" | "_wchdir" => {
        let path = c.either(if name.starts_with("_w") { "W" } else { "" }, 0)?;
        let path = c.resolve(&path)?;
        let result = if name.contains("mkdir") {
            c.w.create_folder(c.h, c.pid, &path)
        } else if name.contains("chdir") {
            match c.w.stat(c.h, c.pid, &path) {
                Ok(s) if s.folder => {
                    c.p()?.cwd = path;
                    Ok(())
                }
                Ok(_) => Err(FileError::NotFolder),
                Err(e) => Err(e),
            }
        } else {
            c.w.remove(c.h, c.pid, &path, name.contains("rmdir"))
        };
        outcome(c, result)?
    },
    "rename" | "_wrename" => {
        let wide = if name == "_wrename" { "W" } else { "" };
        let (from, to) = (c.either(wide, 0)?, c.either(wide, 1)?);
        let (from, to) = (c.resolve(&from)?, c.resolve(&to)?);
        let result = if c.w.stat(c.h, c.pid, &to).is_ok() { Err(FileError::Exists) } else { c.w.rename(c.h, c.pid, &from, &to) };
        outcome(c, result)?
    },
    "_getcwd" | "getcwd" | "_wgetcwd" => {
        let (at, room) = (c.a(0)?, c.int(1)?);
        let path = dos_path(&c.p()?.cwd);
        let wide = name == "_wgetcwd";
        if at == 0 {
            return Ok(Some(if wide { c.p()?.place_wide(&path) } else { c.p()?.place(path.as_bytes()) }.unwrap_or(0)));
        }
        if c.give(wide, at, room.into(), &path)? >= room.into() {
            return errno(c, ERANGE, 0);
        }
        at
    },
    "_fullpath" | "_wfullpath" => {
        let wide = name == "_wfullpath";
        let (at, path, room) = (c.a(0)?, c.either(if wide { "W" } else { "" }, 1)?, c.a(2)?);
        let path = c.full_path(&path);
        if at == 0 {
            return Ok(Some(if wide { c.p()?.place_wide(&path) } else { c.p()?.place(path.as_bytes()) }.unwrap_or(0)));
        }
        if c.give(wide, at, room, &path)? >= room { 0 } else { at }
    },
    "_stat64" | "_wstat64" | "_stat64i32" | "_wstat64i32" | "_stati64" | "_stat32" => {
        let (path, at) = (c.either(if name.starts_with("_w") { "W" } else { "" }, 0)?, c.a(1)?);
        match stat(c, &path)? {
            Some(stat) => put_stat(c, at, stat, name)?,
            None => return errno(c, ENOENT, EOF),
        }
    },
    "_fstat64" | "_fstat64i32" | "_fstati64" | "_fstat32" => {
        let (fd, at) = (c.int(0)? as i32, c.a(1)?);
        let stat = match c.p()?.fds.get(&fd).map(|f| f.object.clone()) {
            Some(Object::File(f)) => Stat { size: files::size_of(&f.lock()), time: c.h.clock() / 1_000_000_000, ..Stat::default() },
            Some(_) => Stat { id: u64::MAX, ..Stat::default() },
            None => return errno(c, EBADF, EOF),
        };
        put_stat(c, at, stat, name)?
    },
    "_umask" => 0,
    "_getpid" | "getpid" => c.pid.into(),
    "tmpnam" | "_tempnam" | "_mktemp" => return errno(c, EACCES, 0),
    "_getch" | "_getche" | "_getwch" | "getch" => {
        // One key, unseen, without waiting for the end of the line.
        flush_all(c)?;
        let t = c.w.terminal(c.pid).ok_or(Stop::Kept)?;
        t.lflag &= !(ICANON | crate::screen::ECHO);
        match t.read(1) {
            Some(b) => {
                t.lflag |= crate::screen::ECHO | ICANON;
                let b = b.first().copied().unwrap_or(26);
                if b == b'\n' { 13 } else { b.into() }
            }
            None => return Err(Stop::Wait(None)),
        }
    },
    "_kbhit" | "kbhit" => {
        let t = c.w.terminal(c.pid).ok_or(Stop::Kept)?;
        t.lflag &= !(ICANON | crate::screen::ECHO);
        t.readable().into()
    },

    // ── Environment, locale, time ────────────────────────────────────────
    "getenv" | "_wgetenv" => {
        let wide = name == "_wgetenv";
        let key = c.either(if wide { "W" } else { "" }, 0)?;
        match kernel32::variable_named(c, &key)? {
            Some(v) if wide => c.p()?.place_wide(&v).unwrap_or(0),
            Some(v) => c.p()?.place(v.as_bytes()).unwrap_or(0),
            None => 0,
        }
    },
    "getenv_s" | "_dupenv_s" => {
        let copy = name == "_dupenv_s";
        let (first, second) = (c.a(0)?, c.a(1)?);
        let key = c.text(if copy { 2 } else { 3 })?;
        let v = kernel32::variable_named(c, &key)?;
        let len = v.as_ref().map_or(0, |v| v.len() as u64 + 1);
        if copy {
            let at = v.and_then(|v| c.p().ok()?.place(v.as_bytes())).unwrap_or(0);
            c.mem()?.put_u64(first, at)?;
            if second != 0 {
                c.mem()?.put_u64(second, len)?;
            }
        } else {
            let room = c.a(2)?;
            c.mem()?.put_u64(first, len)?;
            if let Some(v) = v.filter(|_| len <= room) {
                c.mem()?.write(second, format!("{v}\0").as_bytes())?;
            }
        }
        0
    },
    "_putenv" | "putenv" => {
        let text = c.text(0)?;
        let Some((key, v)) = text.split_once('=') else { return errno(c, EINVAL, EOF) };
        kernel32::set_variable(c, key, (!v.is_empty()).then(|| v.into()))?;
        0
    },
    "_putenv_s" | "_wputenv_s" => {
        let wide = if name.starts_with("_w") { "W" } else { "" };
        let (key, v) = (c.either(wide, 0)?, c.either(wide, 1)?);
        kernel32::set_variable(c, &key, (!v.is_empty()).then_some(v))?;
        0
    },
    "setlocale" | "_wsetlocale" => {
        let at = DATA + LOCALE_TEXT + 16;
        if name == "setlocale" {
            c.mem()?.write(at, b"C\0")?;
        } else {
            c.put_wide(at, "C")?;
        }
        at
    },
    "localeconv" => DATA + LOCALE,
    "___lc_codepage_func" => 65001,
    "___mb_cur_max_func" | "___lc_locale_name_func" | "___lc_collate_cp_func" => if name.contains("mb_cur") { 4 } else { 0 },
    "__pctype_func" => DATA + CTYPE + 2,
    "_get_current_locale" | "_create_locale" => DATA + LOCALE,
    "_free_locale" => 0,
    "time" | "_time64" | "_time32" => {
        let (at, now) = (c.a(0)?, c.h.clock() / 1_000_000_000);
        if at != 0 {
            if name == "_time32" { c.mem()?.put_u32(at, now as u32)? } else { c.mem()?.put_u64(at, now)? }
        }
        now
    },
    "clock" => c.h.now() / 1_000_000,
    "_ftime64" | "_ftime" | "_ftime64_s" => {
        let (at, now) = (c.a(0)?, c.h.clock() / 1_000_000);
        c.mem()?.put_u64(at, now / 1000)?;
        c.mem()?.put_u64(at + 8, now % 1000)?;
        0
    },
    "_timespec64_get" => {
        let (at, now) = (c.a(0)?, c.h.clock());
        c.mem()?.put_u64(at, now / 1_000_000_000)?;
        c.mem()?.put_u64(at + 8, now % 1_000_000_000)?;
        1
    },
    // Local time is UTC.
    "localtime" | "_localtime64" | "gmtime" | "_gmtime64" => {
        let at = c.a(0)?;
        let t = c.mem()?.u64(at)? as i64;
        put_date(c, DATA + TIME, t)?;
        DATA + TIME
    },
    "_localtime64_s" | "_gmtime64_s" => {
        let (to, at) = (c.a(0)?, c.a(1)?);
        let t = c.mem()?.u64(at)? as i64;
        put_date(c, to, t)?;
        0
    },
    "mktime" | "_mktime64" | "_mkgmtime64" | "_mkgmtime" => {
        let at = c.a(0)?;
        let f = get_date(c, at)?;
        let t = ((days_from(f[5] + 1900, f[4] + 1, f[3]) * 24 + f[2]) * 60 + f[1]) * 60 + f[0];
        put_date(c, at, t)?;
        t as u64
    },
    "difftime" | "_difftime64" => {
        let (a, b) = (c.a(0)? as i64, c.a(1)? as i64);
        c.give_float((a - b) as f64)?
    },
    "asctime" | "ctime" | "_ctime64" => {
        let at = c.a(0)?;
        let at = if name == "asctime" { at } else {
            let t = c.mem()?.u64(at)? as i64;
            put_date(c, DATA + TIME, t)?;
            DATA + TIME
        };
        let f = get_date(c, at)?;
        let text = date_text("%a %b %d %H:%M:%S %Y\n", &f) + "\0";
        c.mem()?.write(DATA + TIME_TEXT, text.as_bytes())?;
        DATA + TIME_TEXT
    },
    "strftime" | "wcsftime" => {
        let wide = name == "wcsftime";
        let (to, room, spec, at) = (c.a(0)?, c.a(1)?, c.either(if wide { "W" } else { "" }, 2)?, c.a(3)?);
        let f = get_date(c, at)?;
        let text = date_text(&spec, &f);
        if c.give(wide, to, room, &text)? < room { text.encode_utf16().count() as u64 } else { 0 }
    },
}

// ── Helpers ──────────────────────────────────────────────────────────────

type C<'a, 'b, S, H> = &'a mut Api<'b, S, H>;

fn set_errno<S: Space, H: Host<Space = S>>(c: C<S, H>, code: u32) -> Result<()> {
    Ok(c.mem()?.put_u32(DATA, code)?)
}

/// Set `errno` and return `v`.
fn errno<S: Space, H: Host<Space = S>>(c: C<S, H>, code: u32, v: u64) -> Result<Option<u64>> {
    set_errno(c, code)?;
    Ok(Some(v))
}

fn error_number(e: FileError) -> u32 {
    match e {
        FileError::NotFound => ENOENT,
        FileError::Exists => EEXIST,
        FileError::Denied => EACCES,
        FileError::IsFolder => EACCES,
        FileError::NotFolder => 20,
        FileError::NotEmpty => 41,
        FileError::TooLarge => 27,
        FileError::NoSpace => ENOSPC,
        FileError::BadName => EINVAL,
    }
}

fn outcome<S: Space, H: Host<Space = S>>(c: C<S, H>, result: core::result::Result<(), FileError>) -> Result<u64> {
    match result {
        Ok(()) => Ok(0),
        Err(e) => {
            set_errno(c, error_number(e))?;
            Ok(EOF)
        }
    }
}

fn order(o: core::cmp::Ordering) -> u64 {
    (o as i32 as u32).into()
}

fn find<T: PartialEq>(text: &[T], what: &[T]) -> Option<usize> {
    if what.is_empty() { Some(0) } else { text.windows(what.len()).position(|w| w == what) }
}

fn allocate<S: Space, H: Host<Space = S>>(c: C<S, H>, size: u64) -> Result<u64> {
    match c.p()?.alloc(size) {
        Some(at) => Ok(at),
        None => {
            set_errno(c, ENOMEM)?;
            Ok(0)
        }
    }
}

fn aligned<S: Space, H: Host<Space = S>>(c: C<S, H>, size: u64, align: u64) -> Result<u64> {
    let block = allocate(c, size.saturating_add(align + 8))?;
    if block == 0 {
        return Ok(0);
    }
    let at = (block + 8).next_multiple_of(align);
    c.mem()?.put_u64(at - 8, block)?;
    Ok(at)
}

/// Text of at most `most` bytes that need not end with a zero.
fn bounded<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, most: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    while (out.len() as u64) < most {
        let from = at + out.len() as u64;
        let part = (most - out.len() as u64).min(crate::PAGE - from % crate::PAGE);
        let bytes = c.mem()?.bytes(from, part)?;
        match bytes.iter().position(|&b| b == 0) {
            Some(end) => {
                out.extend(&bytes[..end]);
                break;
            }
            None => out.extend(bytes),
        }
    }
    Ok(out)
}

fn wide_bounded<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, most: u64) -> Result<Vec<u16>> {
    let mut out = Vec::new();
    while (out.len() as u64) < most && out.len() < 1 << 20 {
        match c.mem()?.u16(at + 2 * out.len() as u64)? {
            0 => break,
            unit => out.push(unit),
        }
    }
    Ok(out)
}

fn put_units<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, text: &[u16]) -> Result<()> {
    let bytes: Vec<u8> = text.iter().flat_map(|u| u.to_le_bytes()).collect();
    Ok(c.mem()?.write(at, &bytes)?)
}

/// The first two arguments as texts to compare.
fn pair<S: Space, H: Host<Space = S>>(c: C<S, H>, most: Option<u64>, fold: bool) -> Result<(Vec<u8>, Vec<u8>)> {
    let (a, b) = (c.a(0)?, c.a(1)?);
    let most = most.unwrap_or(u64::MAX);
    let (mut a, mut b) = (bounded(c, a, most)?, bounded(c, b, most)?);
    if fold {
        a.make_ascii_lowercase();
        b.make_ascii_lowercase();
    }
    Ok((a, b))
}

/// Windows' character classes.
pub fn character_type(c: char) -> u16 {
    [
        (c.is_uppercase(), 0x01),
        (c.is_lowercase(), 0x02),
        (c.is_ascii_digit(), 0x04),
        (c.is_whitespace() || c == '\x0B', 0x08),
        (c.is_ascii_punctuation(), 0x10),
        (c.is_control(), 0x20),
        (matches!(c, ' ' | '\t'), 0x40),
        (c.is_ascii_hexdigit(), 0x80),
        (c.is_alphabetic(), 0x100),
    ]
    .iter()
    .filter(|(is, _)| *is)
    .fold(0, |a, (_, bit)| a | bit)
}

pub fn change_case(unit: u16, upper: bool, lower: bool) -> u16 {
    let Some(c) = char::from_u32(unit.into()) else { return unit };
    let new = match (upper, lower) {
        (true, _) => Some(c.to_uppercase()).filter(|u| u.len() == 1).and_then(|mut u| u.next()),
        (_, true) => Some(c.to_lowercase()).filter(|u| u.len() == 1).and_then(|mut u| u.next()),
        _ => None,
    };
    new.and_then(|c| u16::try_from(c as u32).ok()).unwrap_or(unit)
}

fn class<S: Space, H: Host<Space = S>>(c: C<S, H>, is: impl Fn(char) -> bool) -> Result<u64> {
    let v = c.int(0)?;
    Ok(char::from_u32(v).is_some_and(is).into())
}

fn math(name: &str, v: f64) -> f64 {
    match name {
        "sin" => libm::sin(v),
        "cos" => libm::cos(v),
        "tan" => libm::tan(v),
        "asin" => libm::asin(v),
        "acos" => libm::acos(v),
        "atan" => libm::atan(v),
        "sinh" => libm::sinh(v),
        "cosh" => libm::cosh(v),
        "tanh" => libm::tanh(v),
        "asinh" => libm::asinh(v),
        "acosh" => libm::acosh(v),
        "atanh" => libm::atanh(v),
        "exp" => libm::exp(v),
        "exp2" => libm::exp2(v),
        "expm1" => libm::expm1(v),
        "log" => libm::log(v),
        "log2" => libm::log2(v),
        "log10" => libm::log10(v),
        "log1p" => libm::log1p(v),
        "sqrt" => libm::sqrt(v),
        "cbrt" => libm::cbrt(v),
        "floor" => libm::floor(v),
        "ceil" => libm::ceil(v),
        "round" => libm::round(v),
        "trunc" => libm::trunc(v),
        "rint" | "nearbyint" => libm::rint(v),
        "erf" => libm::erf(v),
        "erfc" => libm::erfc(v),
        "tgamma" => libm::tgamma(v),
        "lgamma" => libm::lgamma(v),
        _ => libm::fabs(v),
    }
}

fn math2(name: &str, a: f64, b: f64) -> f64 {
    match name.trim_start_matches('_') {
        "pow" => libm::pow(a, b),
        "atan2" => libm::atan2(a, b),
        "fmod" => libm::fmod(a, b),
        "hypot" => libm::hypot(a, b),
        "fmin" => libm::fmin(a, b),
        "fmax" => libm::fmax(a, b),
        "remainder" => libm::remainder(a, b),
        "fdim" => libm::fdim(a, b),
        "nextafter" => libm::nextafter(a, b),
        _ => libm::copysign(a, b),
    }
}

// ── Sorting with the program's own comparison ────────────────────────────

/// Binary insertion: as few comparisons as possible, since each is a call into
/// the program.  With a key it is a search instead.
pub struct Sort {
    base: u64,
    size: u64,
    compare: u64,
    /// Elements in order, by their place in the original.
    order: Vec<u32>,
    next: u32,
    low: u32,
    high: u32,
    key: Option<u64>,
    count: u32,
}

fn next_compare<S: Space, H: Host<Space = S>>(c: C<S, H>, mut s: Sort) -> Result<u64> {
    if let Some(key) = s.key {
        if s.next == 0 {
            (s.next, s.high) = (1, s.count);
        }
        if s.low >= s.high {
            return Ok(0);
        }
        let middle = s.base + u64::from((s.low + s.high) / 2) * s.size;
        return c.enter(s.compare, &[key, middle], What::Sort(s));
    }
    while s.low >= s.high {
        if s.next > 0 {
            s.order.insert(s.low as usize, s.next - 1);
        }
        if s.next == s.count {
            // Everything has its place: move the elements there.
            let len = u64::from(s.count) * s.size;
            let old = c.mem()?.bytes(s.base, len)?;
            let size = s.size as usize;
            let mut new = Vec::with_capacity(old.len());
            for &i in &s.order {
                new.extend(&old[i as usize * size..][..size]);
            }
            c.mem()?.write(s.base, &new)?;
            return Ok(0);
        }
        s.next += 1;
        (s.low, s.high) = (0, s.order.len() as u32);
        // Sorted input is common: look at the end first.
        if s.high > 0 {
            break;
        }
    }
    let middle = s.order[probe(&s) as usize];
    let args = [s.next - 1, middle].map(|i| s.base + u64::from(i) * s.size);
    c.enter(s.compare, &args, What::Sort(s))
}

fn probe(s: &Sort) -> u32 {
    if s.high == s.order.len() as u32 && s.low == 0 { s.high - 1 } else { (s.low + s.high) / 2 }
}

pub fn sorted<S: Space, H: Host<Space = S>>(c: C<S, H>, mut s: Sort, result: i32) -> Result<u64> {
    if s.key.is_some() {
        let middle = (s.low + s.high) / 2;
        match result {
            0 => return Ok(s.base + u64::from(middle) * s.size),
            1.. => s.low = middle + 1,
            _ => s.high = middle,
        }
    } else {
        let middle = probe(&s);
        if result < 0 {
            s.high = middle;
        } else {
            s.low = middle + 1;
        }
    }
    next_compare(c, s)
}

// ── printf ───────────────────────────────────────────────────────────────

/// Arguments of the current call from `next` on, or a `va_list`.
struct Values<'a, 'b, S, H> {
    c: C<'a, 'b, S, H>,
    list: Option<u64>,
    next: u64,
}

impl<S: Space, H: Host<Space = S>> Values<'_, '_, S, H> {
    fn take(&mut self) -> Result<u64> {
        let i = self.next;
        self.next += 1;
        match self.list {
            Some(list) => Ok(self.c.mem()?.u64(list + 8 * i)?),
            None => self.c.a(i),
        }
    }
}

impl<S: Space, H: Host<Space = S>> Args for Values<'_, '_, S, H> {
    type Error = Stop;
    fn int(&mut self) -> Result<u64> {
        self.take()
    }
    fn float(&mut self) -> Result<f64> {
        // Variable arguments are in the integer registers too.
        self.take().map(f64::from_bits)
    }
    fn text(&mut self, at: u64, wide: bool, max: Option<usize>) -> Result<Vec<u8>> {
        let max = max.map_or(u64::MAX, |m| m as u64);
        if wide {
            Ok(String::from_utf16_lossy(&wide_bounded(self.c, at, max)?).into_bytes())
        } else {
            bounded(self.c, at, max)
        }
    }
    fn count(&mut self, at: u64, n: u32) -> Result<()> {
        Ok(self.c.mem()?.put_u32(at, n)?)
    }
}

fn print_from<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool, spec: u64, list: Option<u64>, next: u64) -> Result<Vec<u8>> {
    let spec = if wide { c.wide(spec)?.into_bytes() } else { c.a(spec).and_then(|at| Ok(c.mem()?.cstr(at)?))? };
    format::print(&spec, wide, &mut Values { c, list, next })
}

/// Format is argument `spec`, its values are the arguments from `next` on.
fn print<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool, spec: u64, next: u64) -> Result<Vec<u8>> {
    print_from(c, wide, spec, None, next)
}

fn print_list<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool, spec: u64, list: u64) -> Result<Vec<u8>> {
    print_from(c, wide, spec, Some(list), 0)
}

fn put_text<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool, room: u64, text: &[u8], c99: bool) -> Result<u64> {
    let to = c.a(0)?;
    put_text_at(c, wide, to, room, text, c99)
}

/// `c99`: always end with a zero and return the full length.
fn put_text_at<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool, to: u64, room: u64, text: &[u8], c99: bool) -> Result<u64> {
    let (mut bytes, unit) = if wide {
        (String::from_utf8_lossy(text).encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>(), 2)
    } else {
        (text.to_vec(), 1)
    };
    let len = (bytes.len() / unit) as u64;
    if to != 0 && room > 0 {
        if len < room {
            bytes.extend(&[0; 2][..unit]);
        } else {
            bytes.truncate(room as usize * unit);
            if c99 {
                let end = bytes.len();
                bytes[end - unit..].fill(0);
            }
        }
        c.mem()?.write(to, &bytes)?;
    }
    Ok(if len < room || c99 || to == 0 { len } else { EOF })
}

fn store<S: Space, H: Host<Space = S>>(c: C<S, H>, found: Vec<Found>, early: bool, list: Option<u64>, next: u64) -> Result<u64> {
    if early {
        return Ok(EOF);
    }
    let n = found.len() as u64;
    let mut values = Values { c, list, next };
    for item in found {
        let at = values.take()?;
        let mem = values.c.mem()?;
        match item {
            Found::Int(v, size) => mem.write(at, &v.to_le_bytes()[..size])?,
            Found::Float(v, 8) => mem.put_u64(at, v.to_bits())?,
            Found::Float(v, _) => mem.put_u32(at, (v as f32).to_bits())?,
            Found::Text(mut text, end) => {
                if end {
                    text.push(0);
                }
                mem.write(at, &text)?;
            }
        }
    }
    Ok(n)
}

fn scan_stream<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64, spec: &str, list: Option<u64>, next: u64) -> Result<u64> {
    loop {
        let s = stream_of(c, stream)?;
        let (input, eof): (Vec<u8>, bool) = (s.input.iter().copied().collect(), s.eof);
        let (found, used, early) = format::scan(spec.as_bytes(), &input);
        // More input could change the result while it was used up.
        if used < input.len() && !early || eof {
            s.input.drain(..used);
            return store(c, found, early, list, next);
        }
        if input.last() == Some(&b'\n') && !early {
            s.input.drain(..used);
            return store(c, found, early, list, next);
        }
        fill(c, stream)?;
    }
}

// ── Streams ──────────────────────────────────────────────────────────────

fn stream_of<'a, S: Space, H: Host<Space = S>>(c: &'a mut Api<S, H>, at: u64) -> Result<&'a mut Stream> {
    c.state()?.streams.get_mut(&at).ok_or(Stop::Fault)
}

fn object_of<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64) -> Result<Object> {
    let fd = stream_of(c, stream)?.fd;
    Ok(c.p()?.fds.get(&fd).map_or(Object::Null, |f| f.object.clone()))
}

/// Everything goes out, or `EOF`.
fn put_out<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64, text: &[u8]) -> Result<u64> {
    let object = object_of(c, stream)?;
    if matches!(object, Object::Terminal) {
        kernel32::write(c, &object, text, None)?;
        return Ok(text.len() as u64);
    }
    // A full pipe makes the whole call start again: make room first.
    if stream_of(c, stream)?.out.len() >= 4096 && flush(c, stream)? == EOF {
        return Ok(EOF);
    }
    let s = stream_of(c, stream)?;
    if s.text {
        for part in text.split_inclusive(|&b| b == b'\n') {
            match part.strip_suffix(b"\n") {
                Some(line) => {
                    s.out.extend(line);
                    s.out.extend(b"\r\n");
                }
                None => s.out.extend(part),
            }
        }
    } else {
        s.out.extend(text);
    }
    Ok(text.len() as u64)
}

fn put_character<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64, v: u32, wide: bool) -> Result<u64> {
    let mut utf8 = [0; 4];
    let text = match char::from_u32(v & 0xFFFF).filter(|_| wide) {
        Some(ch) => ch.encode_utf8(&mut utf8).as_bytes(),
        None => &[v as u8],
    };
    Ok(match put_out(c, stream, text)? {
        EOF => EOF,
        _ if wide => (v & 0xFFFF).into(),
        _ => (v & 0xFF).into(),
    })
}

fn flush<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64) -> Result<u64> {
    let out = core::mem::take(&mut stream_of(c, stream)?.out);
    if out.is_empty() {
        return Ok(0);
    }
    let object = object_of(c, stream)?;
    match kernel32::write(c, &object, &out, None) {
        Ok(_) => Ok(0),
        Err(Stop::Wait(until)) => {
            stream_of(c, stream)?.out = out;
            Err(Stop::Wait(until))
        }
        Err(Stop::Error(..)) => {
            stream_of(c, stream)?.error = true;
            Ok(EOF)
        }
        Err(e) => Err(e),
    }
}

pub fn flush_all<S: Space, H: Host<Space = S>>(c: C<S, H>) -> Result<u64> {
    let streams: Vec<u64> = c.state()?.streams.iter().filter(|(_, s)| !s.out.is_empty()).map(|(&at, _)| at).collect();
    for at in streams {
        flush(c, at)?;
    }
    Ok(0)
}

/// Read more into a stream's buffer, or note its end.
fn fill<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64) -> Result<()> {
    flush(c, stream)?;
    let object = object_of(c, stream)?;
    let text = stream_of(c, stream)?.text;
    let data = match kernel32::read(c, &object, 4096, None) {
        Err(Stop::Error(BROKEN_PIPE, _)) => Vec::new(),
        Err(Stop::Error(..)) => {
            stream_of(c, stream)?.error = true;
            Vec::new()
        }
        data => data?,
    };
    let s = stream_of(c, stream)?;
    s.eof = data.is_empty();
    s.input.extend(data.into_iter().filter(|&b| !text || b != b'\r'));
    Ok(())
}

/// Up to `max` bytes, or up to the end of a line.
fn get_in<S: Space, H: Host<Space = S>>(c: C<S, H>, stream: u64, max: usize, line: bool) -> Result<Vec<u8>> {
    loop {
        let s = stream_of(c, stream)?;
        let have = match s.input.iter().take(max).position(|&b| line && b == b'\n') {
            Some(i) => Some(i + 1),
            None if s.input.len() >= max || s.eof => Some(s.input.len().min(max)),
            None => None,
        };
        if let Some(n) = have {
            let data = s.input.drain(..n).collect();
            // The end only counts once it has been read.
            if n > 0 && s.input.is_empty() && n == max {
                s.eof = false;
            }
            return Ok(data);
        }
        fill(c, stream)?;
    }
}

fn open<S: Space, H: Host<Space = S>>(c: C<S, H>, path: &str, mode: OpenMode) -> Result<Option<i32>> {
    let path = match c.resolve(path) {
        Err(Stop::Error(..)) => {
            set_errno(c, ENOENT)?;
            return Ok(None);
        }
        path => path?,
    };
    let result = match c.w.open(c.h, c.pid, &path, mode) {
        Ok(Object::Folder(_)) => Err(FileError::Denied),
        other => other,
    };
    match result {
        Ok(object) => match c.w.install(c.pid, files::Fd::new(object), 3) {
            Some(fd) => return Ok(Some(fd)),
            None => set_errno(c, EMFILE)?,
        },
        Err(e) => set_errno(c, error_number(e))?,
    }
    Ok(None)
}

fn open_stream<S: Space, H: Host<Space = S>>(c: C<S, H>, path: &str, mode: &str) -> Result<u64> {
    let (first, plus) = (mode.trim_start().chars().next(), mode.contains('+'));
    let mode_bits = OpenMode {
        read: first == Some('r') || plus,
        write: first != Some('r') || plus,
        append: first == Some('a'),
        create: first != Some('r'),
        exclusive: mode.contains('x'),
        truncate: first == Some('w'),
    };
    match open(c, path, mode_bits)? {
        Some(fd) => new_stream(c, fd, !mode.contains('b')),
        None => Ok(0),
    }
}

fn new_stream<S: Space, H: Host<Space = S>>(c: C<S, H>, fd: i32, text: bool) -> Result<u64> {
    let state = c.state()?;
    let free = (3..MOST_STREAMS).map(|i| DATA + STREAMS + STREAM * i).find(|at| !state.streams.contains_key(at));
    let Some(at) = free else {
        set_errno(c, EMFILE)?;
        return Ok(0);
    };
    state.streams.insert(at, Stream { fd, text, ..Stream::default() });
    c.mem()?.put_u32(at + STREAM_FD, fd as u32)?;
    Ok(at)
}

fn stat<S: Space, H: Host<Space = S>>(c: C<S, H>, path: &str) -> Result<Option<Stat>> {
    match c.resolve(path) {
        Ok(path) => Ok(c.w.stat(c.h, c.pid, &path).ok()),
        Err(Stop::Error(..)) => Ok(None),
        Err(e) => Err(e),
    }
}

fn put_stat<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, stat: Stat, name: &str) -> Result<u64> {
    let mode = match (stat.folder, stat.id) {
        (true, _) => 0o040777,
        (_, u64::MAX) => 0o020666,
        _ => 0o100777,
    };
    let mem = c.mem()?;
    // `i32` in the name: the size has 32 bits; `32`: times too.
    let narrow = name.ends_with("i32");
    let len = if narrow { 48 } else if name.ends_with("32") { 36 } else { 56 };
    mem.fill(at, len, 0)?;
    mem.put_u16(at + 6, mode as u16)?;
    mem.put_u16(at + 8, 1)?;
    match len {
        48 => {
            mem.put_u32(at + 20, stat.size as u32)?;
            for i in 0..3 {
                mem.put_u64(at + 24 + 8 * i, stat.time)?;
            }
        }
        36 => {
            mem.put_u32(at + 20, stat.size as u32)?;
            for i in 0..3 {
                mem.put_u32(at + 24 + 4 * i, stat.time as u32)?;
            }
        }
        _ => {
            mem.put_u64(at + 24, stat.size)?;
            for i in 0..3 {
                mem.put_u64(at + 32 + 8 * i, stat.time)?;
            }
        }
    }
    Ok(0)
}

// ── Dates ────────────────────────────────────────────────────────────────

pub struct Date {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    /// Sunday is 0.
    pub weekday: i64,
    pub day_of_year: i64,
}

/// Days from 1970 to a date; the month may be out of range.
pub fn days_from(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (year + (month - 1).div_euclid(12), (month - 1).rem_euclid(12) + 1);
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

impl Date {
    pub fn of(seconds: i64) -> Self {
        let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let of_era = z.rem_euclid(146_097);
        let y = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * y + y / 4 - y / 100);
        let m = (5 * of_year + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        let year = y + era * 400 + i64::from(month <= 2);
        Date {
            year,
            month,
            day: of_year - (153 * m + 2) / 5 + 1,
            hour: rest / 3600,
            minute: rest / 60 % 60,
            second: rest % 60,
            weekday: (days + 4).rem_euclid(7),
            day_of_year: days - days_from(year, 1, 1),
        }
    }
}

/// Write a `struct tm`.
fn put_date<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, t: i64) -> Result<()> {
    let d = Date::of(t.clamp(-62_135_596_800, 253_402_300_799));
    let fields = [d.second, d.minute, d.hour, d.day, d.month - 1, d.year - 1900, d.weekday, d.day_of_year, 0];
    let bytes: Vec<u8> = fields.iter().flat_map(|&v| (v as i32).to_le_bytes()).collect();
    Ok(c.mem()?.write(at, &bytes)?)
}

fn get_date<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<[i64; 9]> {
    let mut out = [0; 9];
    for (i, v) in out.iter_mut().enumerate() {
        *v = i64::from(c.mem()?.u32(at + 4 * i as u64)? as i32);
    }
    Ok(out)
}

fn date_text(spec: &str, f: &[i64; 9]) -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
    ];
    let [second, minute, hour, day, month, year, weekday, of_year, _] = *f;
    let (day_name, month_name) = (DAYS[weekday.rem_euclid(7) as usize], MONTHS[month.rem_euclid(12) as usize]);
    let mut out = String::new();
    let mut chars = spec.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut kind = chars.next();
        if kind == Some('#') {
            kind = chars.next();
        }
        let part = match kind {
            Some('Y') => format!("{}", year + 1900),
            Some('y') => format!("{:02}", year.rem_euclid(100)),
            Some('m') => format!("{:02}", month + 1),
            Some('d') => format!("{day:02}"),
            Some('e') => format!("{day:2}"),
            Some('H') => format!("{hour:02}"),
            Some('I') => format!("{:02}", (hour + 11) % 12 + 1),
            Some('M') => format!("{minute:02}"),
            Some('S') => format!("{second:02}"),
            Some('p') => if hour < 12 { "AM" } else { "PM" }.to_string(),
            Some('a') => day_name[..3].to_string(),
            Some('A') => day_name.to_string(),
            Some('b' | 'h') => month_name[..3].to_string(),
            Some('B') => month_name.to_string(),
            Some('j') => format!("{:03}", of_year + 1),
            Some('w') => format!("{weekday}"),
            Some('c') => date_text("%a %b %d %H:%M:%S %Y", f),
            Some('x' | 'D') => date_text("%m/%d/%y", f),
            Some('X' | 'T') => date_text("%H:%M:%S", f),
            Some('F') => date_text("%Y-%m-%d", f),
            Some('R') => date_text("%H:%M", f),
            Some('Z') => "UTC".to_string(),
            Some('z') => "+0000".to_string(),
            Some('n') => "\n".to_string(),
            Some('t') => "\t".to_string(),
            Some('%') => "%".to_string(),
            _ => String::new(),
        };
        out += &part;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for t in [0, 951_782_400, 1_700_000_000, -86_400, 4_102_444_799] {
            let d = Date::of(t);
            let back = ((days_from(d.year, d.month, d.day) * 24 + d.hour) * 60 + d.minute) * 60 + d.second;
            assert_eq!(back, t);
        }
        let d = Date::of(1_700_000_000);
        assert_eq!((d.year, d.month, d.day, d.weekday), (2023, 11, 14, 2));
        assert_eq!(days_from(2023, 13, 1), days_from(2024, 1, 1));
    }
}
