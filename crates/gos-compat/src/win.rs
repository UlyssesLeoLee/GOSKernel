//! What a Windows program finds around it: thunks for the built-in functions,
//! its environment and thread blocks, a heap, and calls back into the program.
//!
//! Every built-in function is a thunk that traps into this library.  There is
//! no foreign code in the address space but the program's own.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use spin::Mutex;

use crate::cpu::Regs;
use crate::crt::{self, Sort, Stream};
use crate::files::{self, FileError, Host, Object};
use crate::kernel32;
use crate::mem::{Fault, Memory, Space, EXEC, PAGE, READ, TOP, WRITE};
use crate::pe::{Module, Symbol};
use crate::seh;
use crate::world::{Flow, Pid, Process, Program, Tid, World};

/// Fixed places in the address space.
const SYSTEM: u64 = 0x7D_0000_0000;
const MISSING: u64 = SYSTEM + 0x10_0000;
pub const DATA: u64 = SYSTEM + 0x20_0000;
const DATA_SIZE: u64 = 0x1_0000;
pub const PEB: u64 = SYSTEM + 0x30_0000;
/// Handles of the built-in DLLs.
const LIBRARIES: u64 = SYSTEM + 0x40_0000;
/// The page that Windows shares with every program: time, version.
const SHARED: u64 = 0x7FFE_0000;

/// Returning here ends a call that this library made into the program.
pub const RETURN: u64 = SYSTEM;
const MISSING_FROM: usize = 0x1_0000;
const MOST_MISSING: usize = 0x4000;

pub const TEB_TLS: u64 = 0x1480;
const LAST_ERROR: u64 = 0x68;
const TLS_SLOTS: u32 = 64;

/// Windows error codes.
pub const INVALID_FUNCTION: u32 = 1;
pub const FILE_NOT_FOUND: u32 = 2;
pub const PATH_NOT_FOUND: u32 = 3;
pub const ACCESS_DENIED: u32 = 5;
pub const INVALID_HANDLE: u32 = 6;
pub const NOT_ENOUGH_MEMORY: u32 = 8;
pub const NO_MORE_FILES: u32 = 18;
pub const NOT_SUPPORTED: u32 = 50;
pub const INVALID_PARAMETER: u32 = 87;
pub const BROKEN_PIPE: u32 = 109;
pub const INSUFFICIENT_BUFFER: u32 = 122;
pub const MOD_NOT_FOUND: u32 = 126;
pub const PROC_NOT_FOUND: u32 = 127;
pub const ALREADY_EXISTS: u32 = 183;
pub const ENVVAR_NOT_FOUND: u32 = 203;
pub const TIMEOUT: u32 = 1460;

pub fn error_code(e: FileError) -> u32 {
    match e {
        FileError::NotFound => FILE_NOT_FOUND,
        FileError::Exists => ALREADY_EXISTS,
        FileError::Denied | FileError::IsFolder => ACCESS_DENIED,
        FileError::NotFolder => 267,
        FileError::NotEmpty => 145,
        FileError::TooLarge => 223,
        FileError::NoSpace => 112,
        FileError::BadName => 123,
    }
}

pub enum Stop {
    /// Remember the error and return this.
    Error(u32, u64),
    Wait(Option<u64>),
    Kept,
    /// The program passed an address it may not use.
    Fault,
}

pub type Result<T> = core::result::Result<T, Stop>;

impl From<Fault> for Stop {
    fn from(_: Fault) -> Self {
        Stop::Fault
    }
}

/// The usual way to fail: return zero.
pub fn fail<T>(code: u32) -> Result<T> {
    Err(Stop::Error(code, 0))
}

impl From<FileError> for Stop {
    fn from(e: FileError) -> Self {
        Stop::Error(error_code(e), 0)
    }
}

// ── State ────────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct Thread {
    pub exit: Option<Arc<Mutex<Option<u32>>>>,
    pub teb: u64,
    /// Calls into the program that have not returned yet.
    pub frames: Vec<Frame>,
    /// Lowest and highest address of the stack.
    pub stack: (u64, u64),
    pub suspended: u32,
    /// The current wait has already released its lock.
    pub released: bool,
    /// Its timeout has passed; it only needs the lock back.
    pub expired: bool,
    /// End of a wait that a timer cuts into pieces.
    pub deadline: Option<u64>,
    /// Bytes of the current write that a full pipe has already taken.
    pub written: usize,
}

pub struct Frame {
    /// Where the program goes on afterwards.
    pub rsp: u64,
    pub rip: u64,
    pub what: What,
}

/// A call and up to three arguments.
pub type Call = (u64, [u64; 3]);

pub enum What {
    /// The thread's own function.
    Thread,
    /// A row of calls; `check` stops at the first that does not return zero.
    Calls { queue: VecDeque<Call>, check: bool, then: Then },
    Sort(Sort),
    /// `InitOnceExecuteOnce`: the flag and where the context went.
    Once(u64, u64),
    Raise(seh::Raise),
    Unwind(seh::Unwind),
    Scope(seh::Scope),
}

#[derive(Clone, Copy)]
pub enum Then {
    /// Call the thread's function.
    Enter(u64, u64),
    ExitThread(u32),
    ExitProcess(u32),
    Return(u64),
}

#[derive(Default)]
pub struct State {
    pub modules: Vec<Module>,
    pub heap: Heap,
    pub env: Vec<(String, String)>,
    /// Command line, narrow and wide, in the program's memory.
    pub command: (u64, u64),
    /// What `VirtualAlloc` handed out.
    pub regions: BTreeMap<u64, u64>,
    pub tls: BTreeSet<u32>,
    pub fls: BTreeMap<u32, u64>,
    pub streams: BTreeMap<u64, Stream>,
    pub at_exit: Vec<u64>,
    pub ending: bool,
    missing: Vec<String>,
    pub vectored: Vec<u64>,
    pub filter: u64,
    pub random: u32,
    /// Typed text that a wide read has not taken yet.
    pub typed: VecDeque<u16>,
    pub token: u64,
}

// ── Names ────────────────────────────────────────────────────────────────

fn names() -> impl Iterator<Item = &'static str> {
    [kernel32::NAMES, crt::NAMES, seh::NAMES].into_iter().flatten().copied()
}

/// The function that a Windows program calls with `eax`, for traces.
pub fn function_name(number: u64) -> Option<&'static str> {
    names().nth(usize::try_from(number).ok()?.checked_sub(1)?)
}

/// Exported variables of the C runtime, as offsets into the data block.
const VARIABLES: &[(&str, u64)] = &[
    ("_fmode", 0x10),
    ("_commode", 0x18),
    ("_acmdln", 0x20),
    ("_wcmdln", 0x28),
    ("__argc", 0x30),
    ("__argv", 0x38),
    ("__wargv", 0x40),
    ("_environ", 0x48),
    ("_wenviron", 0x50),
    ("__initenv", 0x58),
    ("__winitenv", 0x60),
    ("_pgmptr", 0x68),
    ("_wpgmptr", 0x70),
    ("_timezone", 0x78),
    ("_daylight", 0x80),
    ("_HUGE", 0x88),
    ("__mb_cur_max", 0x90),
    ("_adjust_fdiv", 0x98),
    ("_pctype", 0xA0),
    ("_iob", crt::STREAMS),
];

pub fn variable(name: &str) -> u64 {
    DATA + VARIABLES.iter().find(|(n, _)| *n == name).map_or(0, |v| v.1)
}

/// Address of a built-in function or variable.
pub fn builtin(name: &str) -> Option<u64> {
    match names().position(|n| n == name) {
        Some(i) => Some(SYSTEM + 16 * (i as u64 + 1)),
        None => VARIABLES.iter().find(|(n, _)| *n == name).map(|(_, at)| DATA + at),
    }
}

/// Windows Sockets are commonly imported by number.
pub fn by_ordinal(dll: &str, ordinal: u32) -> Option<u64> {
    let name = match (dll, ordinal) {
        ("ws2_32.dll" | "wsock32.dll", 3) => "closesocket",
        ("ws2_32.dll" | "wsock32.dll", 23) => "socket",
        ("ws2_32.dll" | "wsock32.dll", 111) => "WSAGetLastError",
        ("ws2_32.dll" | "wsock32.dll", 115) => "WSAStartup",
        ("ws2_32.dll" | "wsock32.dll", 116) => "WSACleanup",
        _ => return None,
    };
    builtin(name)
}

/// DLLs that are always the built-in ones.
pub fn is_core(dll: &str) -> bool {
    matches!(dll, "kernel32.dll" | "kernelbase.dll" | "ntdll.dll" | "msvcrt.dll" | "ucrtbase.dll" | "user32.dll" | "gdi32.dll")
        || dll.starts_with("api-ms-win-")
        || dll.starts_with("ext-ms-")
}

/// DLLs that are built in unless the program brings its own.
const LIBRARY_NAMES: &[&str] = &[
    "kernel32.dll", "ntdll.dll", "kernelbase.dll", "msvcrt.dll", "ucrtbase.dll", "advapi32.dll", "user32.dll", "ws2_32.dll",
    "shell32.dll", "bcrypt.dll", "bcryptprimitives.dll", "userenv.dll", "psapi.dll", "winmm.dll", "ole32.dll", "gdi32.dll",
    "wsock32.dll", "dbghelp.dll", "vcruntime140.dll", "vcruntime140_1.dll", "shlwapi.dll", "version.dll", "secur32.dll",
    "powrprof.dll", "iphlpapi.dll", "crypt32.dll", "oleaut32.dll", "synchronization.dll",
];

pub fn is_builtin(dll: &str) -> bool {
    is_core(dll) || LIBRARY_NAMES.contains(&dll)
}

/// Handle of a built-in DLL.
pub fn library(dll: &str) -> Option<u64> {
    let i = match LIBRARY_NAMES.iter().position(|n| *n == dll) {
        Some(i) => i,
        None if is_core(dll) => 0,
        None => return None,
    };
    Some(LIBRARIES + 0x1_0000 * i as u64)
}

pub fn library_name(handle: u64) -> Option<&'static str> {
    let i = handle.checked_sub(LIBRARIES)? / 0x1_0000;
    LIBRARY_NAMES.get(i as usize).copied()
}

/// A stand-in for a function that is not there; calling it ends the program.
pub fn missing<S: Space>(p: &mut Process<S>, dll: &str, symbol: &Symbol) -> Option<u64> {
    let i = p.win.missing.len();
    if i >= MOST_MISSING {
        return None;
    }
    let at = MISSING + 16 * i as u64;
    if at % PAGE == 0 {
        p.mem.map(at, PAGE, READ | EXEC)?;
    }
    p.mem.poke(at, &thunk(MISSING_FROM + i)).ok()?;
    p.win.missing.push(match symbol {
        Symbol::Name(name) => format!("{dll} 的 {name}"),
        Symbol::Ordinal(n) => format!("{dll} 的 #{n}"),
    });
    Some(at)
}

/// `mov r10, rcx; mov eax, number; syscall; ret`
fn thunk(number: usize) -> [u8; 11] {
    let n = (number as u32).to_le_bytes();
    [0x49, 0x89, 0xCA, 0xB8, n[0], n[1], n[2], n[3], 0x0F, 0x05, 0xC3]
}

// ── Paths ────────────────────────────────────────────────────────────────

/// `/a/b` as Windows writes it.
pub fn dos_path(path: &str) -> String {
    format!("C:{}", path.replace('/', "\\"))
}

/// The other way round, still relative if it was.
fn plain_path(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\").or(path.strip_prefix(r"\\.\")).or(path.strip_prefix(r"\??\")).unwrap_or(path);
    let path = match path.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => &path[2..],
        _ => path,
    };
    path.replace('\\', "/")
}

pub fn environment(home: &str) -> Vec<String> {
    let home = dos_path(home);
    [
        "COMSPEC=C:\\apps\\cmd.exe".to_string(),
        "OS=Windows_NT".into(),
        "PATH=C:\\apps".into(),
        "PATHEXT=.EXE".into(),
        "PROCESSOR_ARCHITECTURE=AMD64".into(),
        "NUMBER_OF_PROCESSORS=1".into(),
        "SYSTEMROOT=C:\\Windows".into(),
        "SYSTEMDRIVE=C:".into(),
        "windir=C:\\Windows".into(),
        "USERNAME=gos".into(),
        format!("TEMP={home}\\tmp"),
        format!("TMP={home}\\tmp"),
        format!("USERPROFILE={home}"),
        format!("HOME={home}"),
        format!("APPDATA={home}"),
        format!("LOCALAPPDATA={home}"),
    ]
    .to_vec()
}

/// Quote an argument the way Windows programs take it apart again.
fn quote(out: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return out.push_str(arg);
    }
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '"' {
            out.extend(core::iter::repeat_n('\\', slashes + 1));
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    out.extend(core::iter::repeat_n('\\', slashes));
    out.push('"');
}

/// Take a command line apart.
pub fn split(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() {
            return out;
        }
        let (mut word, mut quoted) = (String::new(), false);
        while let Some(c) = chars.next_if(|c| quoted || !matches!(c, ' ' | '\t')) {
            match c {
                '\\' => {
                    let mut n = 1;
                    while chars.next_if_eq(&'\\').is_some() {
                        n += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        word.extend(core::iter::repeat_n('\\', n / 2));
                        if n % 2 == 1 {
                            chars.next();
                            word.push('"');
                        }
                    } else {
                        word.extend(core::iter::repeat_n('\\', n));
                    }
                }
                '"' => quoted = !quoted,
                c => word.push(c),
            }
        }
        out.push(word);
    }
}

// ── Heap ─────────────────────────────────────────────────────────────────

/// Blocks carry a 16-byte header: size asked for, and size of the block with
/// a mark.  Free blocks form a list through their first bytes.  All of that is
/// the program's memory; if it breaks it, it only harms itself.
#[derive(Default)]
pub struct Heap {
    free: BTreeMap<u64, u64>,
    at: u64,
    end: u64,
}

const HEADER: u64 = 16;
const LARGE: u64 = 1 << 16;
const MARK: u64 = 0x5AFE << 48;

impl Heap {
    fn block(size: u64) -> u64 {
        let size = size.max(16) + HEADER;
        if size <= 1024 {
            return size.next_multiple_of(16);
        }
        // Four sizes for each power of two.
        size.next_multiple_of(1 << (size.ilog2() - 2))
    }

    pub fn alloc<S: Space>(&mut self, mem: &mut Memory<S>, size: u64) -> Option<u64> {
        if size > TOP {
            return None;
        }
        if size >= LARGE {
            let len = (size + HEADER).next_multiple_of(PAGE);
            let at = mem.find(len, PAGE)?;
            mem.map(at, len, READ | WRITE)?;
            mem.put_u64(at, size).ok()?;
            mem.put_u64(at + 8, len | MARK).ok()?;
            return Some(at + HEADER);
        }
        let len = Self::block(size);
        let at = match self.free.get(&len) {
            Some(&at) if at != 0 => {
                let next = mem.u64(at + HEADER).ok()?;
                self.free.insert(len, next);
                at
            }
            _ => {
                if self.end - self.at < len {
                    const CHUNK: u64 = 1 << 20;
                    self.at = mem.find(CHUNK, PAGE)?;
                    mem.map(self.at, CHUNK, READ | WRITE)?;
                    self.end = self.at + CHUNK;
                }
                self.at += len;
                self.at - len
            }
        };
        mem.put_u64(at, size).ok()?;
        mem.put_u64(at + 8, len | MARK).ok()?;
        Some(at + HEADER)
    }

    pub fn zeroed<S: Space>(&mut self, mem: &mut Memory<S>, size: u64) -> Option<u64> {
        let at = self.alloc(mem, size)?;
        if size < LARGE {
            mem.fill(at, size, 0).ok()?;
        }
        Some(at)
    }

    /// Size asked for and size of the block.
    fn sizes<S: Space>(mem: &mut Memory<S>, at: u64) -> Option<(u64, u64)> {
        let head = at.checked_sub(HEADER)?;
        let (size, len) = (mem.u64(head).ok()?, mem.u64(head + 8).ok()?);
        (len & 0xFFFF << 48 == MARK && len % 16 == 0).then_some((size, len & !(0xFFFF << 48)))
    }

    pub fn size<S: Space>(mem: &mut Memory<S>, at: u64) -> Option<u64> {
        Self::sizes(mem, at).map(|s| s.0)
    }

    pub fn free<S: Space>(&mut self, mem: &mut Memory<S>, at: u64) -> Option<()> {
        let (size, len) = Self::sizes(mem, at)?;
        let head = at - HEADER;
        mem.put_u64(head + 8, 0).ok()?;
        if size >= LARGE {
            mem.unmap(head, len);
        } else {
            mem.put_u64(at, self.free.get(&len).copied().unwrap_or(0)).ok()?;
            self.free.insert(len, head);
        }
        Some(())
    }

    pub fn realloc<S: Space>(&mut self, mem: &mut Memory<S>, at: u64, size: u64) -> Option<u64> {
        let (old, len) = Self::sizes(mem, at)?;
        if size <= len - HEADER && (size >= LARGE) == (old >= LARGE) {
            mem.put_u64(at - HEADER, size).ok()?;
            return Some(at);
        }
        let new = self.alloc(mem, size)?;
        copy(mem, new, at, old.min(size)).ok()?;
        self.free(mem, at)?;
        Some(new)
    }
}

/// Copy within the program's memory; the ranges may overlap.
pub fn copy<S: Space>(mem: &mut Memory<S>, to: u64, from: u64, len: u64) -> core::result::Result<(), Fault> {
    const PIECE: u64 = 1 << 16;
    let backwards = to > from;
    let mut done = 0;
    while done < len {
        let part = PIECE.min(len - done);
        let at = if backwards { len - done - part } else { done };
        let data = mem.bytes(from + at, part)?;
        mem.write(to + at, &data)?;
        done += part;
    }
    Ok(())
}

// ── Start ────────────────────────────────────────────────────────────────

impl<S: Space> Process<S> {
    pub fn alloc(&mut self, size: u64) -> Option<u64> {
        self.win.heap.zeroed(&mut self.mem, size)
    }

    /// A copy of a text with its zero, in the program's heap.
    pub fn place(&mut self, text: &[u8]) -> Option<u64> {
        let at = self.alloc(text.len() as u64 + 1)?;
        self.mem.write(at, text).ok()?;
        Some(at)
    }

    pub fn place_wide(&mut self, text: &str) -> Option<u64> {
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let at = self.alloc(units.len() as u64 + 2)?;
        self.mem.write(at, &units).ok()?;
        Some(at)
    }

    /// Lists of the arguments or the environment, narrow and wide.
    pub fn place_list(&mut self, items: &[String]) -> Option<(u64, u64)> {
        let size = 8 * (items.len() as u64 + 1);
        let lists = (self.alloc(size)?, self.alloc(size)?);
        for (i, item) in items.iter().enumerate() {
            let (narrow, wide) = (self.place(item.as_bytes())?, self.place_wide(item)?);
            self.mem.put_u64(lists.0 + 8 * i as u64, narrow).ok()?;
            self.mem.put_u64(lists.1 + 8 * i as u64, wide).ok()?;
        }
        Some(lists)
    }

    pub fn environment_list(&self) -> Vec<String> {
        self.win.env.iter().map(|(k, v)| format!("{k}={v}")).collect()
    }
}

/// Everything that is there before the program is loaded.
pub fn prepare<S: Space>(p: &mut Process<S>, program: &Program) -> Option<()> {
    let count = names().count();
    p.mem.map(SYSTEM, 16 * (count as u64 + 1), READ | EXEC)?;
    // The first one is where calls return to: `mov r10, rax`.
    let mut first = thunk(0);
    first[..3].copy_from_slice(&[0x49, 0x89, 0xC2]);
    p.mem.poke(SYSTEM, &first).ok()?;
    for i in 1..=count {
        p.mem.poke(SYSTEM + 16 * i as u64, &thunk(i)).ok()?;
    }
    p.mem.map(DATA, DATA_SIZE, READ | WRITE)?;
    p.mem.map(PEB, 2 * PAGE, READ | WRITE)?;
    p.mem.map(SHARED, PAGE, READ)?;

    let mut shared = [0u8; 0x330];
    for (at, v) in [(4, 0x0FA0_0000u32), (0x260, 19045), (0x264, 1), (0x26C, 10), (0x270, 0)] {
        shared[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    p.mem.poke(SHARED, &shared).ok()?;

    p.win.env = program.env.iter().filter_map(|e| e.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
    p.win.random = 1;
    let mut line = String::new();
    for (i, arg) in program.args.iter().enumerate() {
        if i > 0 {
            line.push(' ');
        }
        quote(&mut line, arg);
    }
    p.win.command = (p.place(line.as_bytes())?, p.place_wide(&line)?);
    let (args, wide_args) = p.place_list(program.args)?;
    let env = p.environment_list();
    let (env, wide_env) = p.place_list(&env)?;
    let (exe, wide_exe) = (p.place(dos_path(&p.exe).as_bytes())?, p.place_wide(&dos_path(&p.exe))?);
    for (name, v) in [
        ("_acmdln", p.win.command.0),
        ("_wcmdln", p.win.command.1),
        ("__argc", program.args.len() as u64),
        ("__argv", args),
        ("__wargv", wide_args),
        ("_environ", env),
        ("_wenviron", wide_env),
        ("__initenv", env),
        ("__winitenv", wide_env),
        ("_pgmptr", exe),
        ("_wpgmptr", wide_exe),
        ("_HUGE", f64::INFINITY.to_bits()),
        ("__mb_cur_max", 4),
        ("_fmode", 0x4000),
        ("_pctype", DATA + crt::CTYPE + 2),
    ] {
        p.mem.put_u64(variable(name), v).ok()?;
    }
    crt::prepare(p)?;

    // Process block and parameters, for programs that look for themselves.
    let parameters = PEB + PAGE;
    let command = p.win.command.1;
    let folder = p.place_wide(&(dos_path(&p.cwd) + "\\"))?;
    for (at, text, len) in [(0x38, folder, p.cwd.len() + 3), (0x60, wide_exe, p.exe.len() + 2), (0x70, command, line.encode_utf16().count())] {
        p.mem.put_u32(parameters + at, (2 * len as u32) | (2 * len as u32 + 2) << 16).ok()?;
        p.mem.put_u64(parameters + at + 8, text).ok()?;
    }
    for (i, at) in [0x20, 0x28, 0x30].into_iter().enumerate() {
        p.mem.put_u64(parameters + at, handle(i as i32)).ok()?;
    }
    for (at, v) in [(0x20, parameters), (0x30, HEAP), (0x118, 10), (0x120, 19045), (0xB8, 1)] {
        p.mem.put_u64(PEB + at, v).ok()?;
    }
    Some(())
}

/// The handle of the one heap.
pub const HEAP: u64 = 0x10_0000;

pub fn handle(fd: i32) -> u64 {
    (fd as u64 + 1) * 4
}

pub fn fd_of(handle: u64) -> i32 {
    if handle % 4 == 0 && handle > 0 && handle < 1 << 16 { (handle / 4) as i32 - 1 } else { -1 }
}

/// Stack, thread block and thread-local variables.
fn new_thread<S: Space>(p: &mut Process<S>, pid: Pid, tid: Tid, stack: u64) -> Option<(Regs, Thread)> {
    let stack = stack.next_multiple_of(0x1_0000);
    let low = p.mem.find(stack, 0x1_0000)?;
    p.mem.map(low, stack, READ | WRITE)?;
    let high = low + stack;
    let teb = p.mem.find(2 * PAGE, PAGE)?;
    p.mem.map(teb, 2 * PAGE, READ | WRITE)?;
    let list = p.alloc(8 * 64)?;
    for (at, v) in [
        (0x08, high),
        (0x10, low),
        (0x30, teb),
        (0x40, pid.into()),
        (0x48, tid.into()),
        (0x58, list),
        (0x60, PEB),
        (0x1478, low),
    ] {
        p.mem.put_u64(teb + at, v).ok()?;
    }
    for i in 0..p.win.modules.len() {
        fill_tls(p, list, i)?;
    }
    let rsp = high - 0x100;
    let mut regs = Regs::new(RETURN, rsp);
    regs.gs = teb;
    let thread = Thread { teb, stack: (low, high), exit: Some(Arc::default()), ..Thread::default() };
    Some((regs, thread))
}

/// A thread's own copy of a module's thread-local variables.
fn fill_tls<S: Space>(p: &mut Process<S>, list: u64, module: usize) -> Option<()> {
    let Some(tls) = p.win.modules[module].tls.clone() else { return Some(()) };
    let len = tls.data.1 - tls.data.0;
    let at = p.alloc(len + tls.zeroes + 16)?;
    copy(&mut p.mem, at, tls.data.0, len).ok()?;
    p.mem.put_u64(list + 8 * module as u64, at).ok()
}

/// Calls that tell modules about a process or thread that starts or ends.
fn notices<S: Space>(p: &Process<S>, modules: impl Iterator<Item = usize>, reason: u64) -> VecDeque<Call> {
    let mut out = VecDeque::new();
    for i in modules {
        let m = &p.win.modules[i];
        let calls = m.tls.iter().flat_map(|t| t.callbacks.iter()).chain((i > 0 && m.entry != 0).then_some(&m.entry));
        out.extend(calls.map(|&f| (f, [m.base, reason, 0])));
    }
    out
}

const PROCESS_ATTACH: u64 = 1;
const THREAD_ATTACH: u64 = 2;
const THREAD_DETACH: u64 = 3;

pub fn start<S: Space>(p: &mut Process<S>, pid: Pid, base: u64, entry: u64, stack: u64, order: &[usize], seed: u64) -> Option<(Regs, Thread)> {
    p.win.token = seed;
    p.mem.put_u64(PEB + 0x10, base).ok()?;
    let queue = notices(p, order.iter().copied(), PROCESS_ATTACH);
    let (regs, mut thread) = new_thread(p, pid, pid, stack)?;
    let what = What::Calls { queue, check: false, then: Then::Enter(entry, PEB) };
    thread.frames.push(Frame { rsp: regs.rsp, rip: 0, what });
    Some((regs, thread))
}

/// Bring the page with the clocks up to date.
pub fn tick<S: Space, H: Host>(p: &mut Process<S>, h: &H) {
    let mut put = |at: u64, v: u64| {
        let (low, high) = ((v as u32).to_le_bytes(), ((v >> 32) as u32).to_le_bytes());
        // Readers compare the two high parts.
        let _ = p.mem.poke(SHARED + at + 8, &high);
        let _ = p.mem.poke(SHARED + at, &low);
        let _ = p.mem.poke(SHARED + at + 4, &high);
    };
    put(0x08, h.now() / 100);
    put(0x14, file_time(h.clock()));
    put(0x320, h.now() / 1_000_000);
}

/// Nanoseconds since 1970 as 100 ns since 1601.
pub fn file_time(clock: u64) -> u64 {
    clock / 100 + 116_444_736_000_000_000
}

// ── Calls ────────────────────────────────────────────────────────────────

pub struct Api<'a, S, H> {
    pub w: &'a mut World<S>,
    pub h: &'a mut H,
    pub tid: Tid,
    pub pid: Pid,
}

/// `name => result` arms, as a list of names and a dispatcher.
macro_rules! apis {
    ($c:ident, $name:ident; $($($api:literal)|+ => $body:expr,)*) => {
        pub const NAMES: &[&str] = &[$($($api),+),*];
        /// `None` if the function is not one of these.
        pub fn call<S: crate::mem::Space, H: crate::files::Host<Space = S>>(
            $c: &mut crate::win::Api<S, H>,
            $name: &str,
        ) -> crate::win::Result<Option<u64>> {
            Ok(Some(match $name {
                $($($api)|+ => $body,)*
                _ => return Ok(None),
            }))
        }
    };
}
pub(crate) use apis;

pub(crate) fn call<S: Space, H: Host<Space = S>>(w: &mut World<S>, h: &mut H, tid: Tid) -> Flow {
    let Some(task) = w.tasks.get(&tid) else { return Flow::Kept };
    let (number, pid) = (task.regs.rax as usize, task.pid);
    let mut c = Api { w, h, tid, pid };
    match c.dispatch(number) {
        Ok(v) => c.done(v),
        Err(Stop::Error(code, v)) => {
            c.set_last_error(code);
            c.done(v)
        }
        Err(Stop::Wait(until)) => Flow::Wait(until),
        Err(Stop::Kept) => Flow::Kept,
        Err(Stop::Fault) => {
            let name = names().nth(number.wrapping_sub(1)).unwrap_or("?");
            c.kill(&format!("程序出错：传给 {name} 的地址无效"), 0xC000_0005);
            Flow::Kept
        }
    }
}

impl<S: Space, H: Host<Space = S>> Api<'_, S, H> {
    /// The call is over; a later wait starts afresh.
    fn done(&mut self, v: u64) -> Flow {
        if let Some(t) = self.w.tasks.get_mut(&self.tid) {
            (t.futex, t.win.released, t.win.expired, t.win.deadline) = (0, false, false, None);
        }
        Flow::Done(v)
    }

    fn dispatch(&mut self, number: usize) -> Result<u64> {
        if number == 0 {
            let value = self.regs()?.r10;
            return self.returned(value);
        }
        if let Some(i) = number.checked_sub(MISSING_FROM) {
            let name = self.p()?.win.missing.get(i).cloned().unwrap_or_default();
            self.kill(&format!("程序需要 {name}，沙盒还没有提供"), 0xC000_0139);
            return Err(Stop::Kept);
        }
        let Some(name) = names().nth(number - 1) else { return fail(INVALID_FUNCTION) };
        if let Some(v) = kernel32::call(self, name)? {
            return Ok(v);
        }
        if let Some(v) = crt::call(self, name)? {
            return Ok(v);
        }
        seh::call(self, name).map(|v| v.unwrap_or(0))
    }

    pub fn p(&mut self) -> Result<&mut Process<S>> {
        self.w.procs.get_mut(&self.pid).ok_or(Stop::Kept)
    }

    pub fn mem(&mut self) -> Result<&mut Memory<S>> {
        self.p().map(|p| &mut p.mem)
    }

    pub fn state(&mut self) -> Result<&mut State> {
        self.p().map(|p| &mut p.win)
    }

    pub fn regs(&mut self) -> Result<&mut Regs> {
        self.w.tasks.get_mut(&self.tid).map(|t| &mut *t.regs).ok_or(Stop::Kept)
    }

    pub fn thread(&mut self) -> Result<&mut Thread> {
        self.w.tasks.get_mut(&self.tid).map(|t| &mut t.win).ok_or(Stop::Kept)
    }

    /// Argument number `i`.
    pub fn a(&mut self, i: u64) -> Result<u64> {
        let r = self.regs()?;
        Ok(match i {
            0 => r.r10,
            1 => r.rdx,
            2 => r.r8,
            3 => r.r9,
            _ => {
                let at = r.rsp + 8 + 8 * i;
                self.mem()?.u64(at)?
            }
        })
    }

    pub fn int(&mut self, i: u64) -> Result<u32> {
        self.a(i).map(|v| v as u32)
    }

    pub fn float(&mut self, i: usize) -> Result<f64> {
        Ok(f64::from_bits(self.regs()?.xmm(i)))
    }

    pub fn give_float(&mut self, v: f64) -> Result<u64> {
        self.regs()?.set_xmm(0, v.to_bits());
        Ok(0)
    }

    /// Narrow text argument.
    pub fn text(&mut self, i: u64) -> Result<String> {
        let at = self.a(i)?;
        Ok(self.mem()?.string(at)?)
    }

    pub fn wide(&mut self, i: u64) -> Result<String> {
        let at = self.a(i)?;
        Ok(self.mem()?.wide_string(at)?)
    }

    /// Text argument of a function that comes in an `A` and a `W` version.
    pub fn either(&mut self, name: &str, i: u64) -> Result<String> {
        if name.ends_with('W') { self.wide(i) } else { self.text(i) }
    }

    pub fn alloc(&mut self, size: u64) -> Result<u64> {
        self.p()?.alloc(size).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))
    }

    pub fn put_wide(&mut self, at: u64, text: &str) -> Result<()> {
        let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        Ok(self.mem()?.write(at, &bytes)?)
    }

    /// The common way to hand out text: length without the zero, or the size
    /// it takes if there is not enough room.
    pub fn give(&mut self, wide: bool, at: u64, room: u64, text: &str) -> Result<u64> {
        let len = if wide { text.encode_utf16().count() } else { text.len() } as u64;
        if room <= len || at == 0 {
            self.set_last_error(INSUFFICIENT_BUFFER);
            return Ok(len + 1);
        }
        if wide {
            self.put_wide(at, text)?;
        } else {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            self.mem()?.write(at, &bytes)?;
        }
        Ok(len)
    }

    pub fn set_last_error(&mut self, code: u32) {
        let Ok(teb) = self.thread().map(|t| t.teb) else { return };
        if let Ok(mem) = self.mem() {
            let _ = mem.put_u32(teb + LAST_ERROR, code);
        }
    }

    pub fn last_error(&mut self) -> Result<u32> {
        let teb = self.thread()?.teb;
        Ok(self.mem()?.u32(teb + LAST_ERROR)?)
    }

    /// End the program, saying why.
    pub fn kill(&mut self, why: &str, code: u32) {
        if let Ok(session) = self.p().map(|p| p.session) {
            let _ = crt::flush_all(self);
            self.w.report(session, why);
        }
        self.w.end_process(self.h, self.pid, i64::from(code) << 8);
    }

    // ── Paths ────────────────────────────────────────────────────────────

    /// The path that a Windows path means.  Case does not matter.
    pub fn resolve(&mut self, path: &str) -> Result<String> {
        if path.is_empty() {
            return fail(PATH_NOT_FOUND);
        }
        let lower = path.to_ascii_lowercase();
        match lower.as_str() {
            "nul" | r"\\.\nul" => return Ok("/dev/null".into()),
            "con" | "conin$" | "conout$" | r"\\.\con" => return Ok("/dev/tty".into()),
            _ => {}
        }
        let path = self.w.path(self.pid, &plain_path(path));
        if self.h.stat(&path).is_some() {
            return Ok(path);
        }
        let mut at = String::new();
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let folder = if at.is_empty() { "/" } else { &at };
            let next = format!("{at}/{part}");
            let found = if self.h.stat(&next).is_some() {
                None
            } else {
                let part = part.to_lowercase();
                self.h.list(folder).unwrap_or_default().into_iter().find(|(n, _)| n.to_lowercase() == part)
            };
            at = match found {
                Some((name, _)) => format!("{at}/{name}"),
                None => next,
            };
        }
        Ok(at)
    }

    /// Absolute path, in Windows' form.
    pub fn full_path(&mut self, path: &str) -> String {
        dos_path(&self.w.path(self.pid, &plain_path(path)))
    }

    // ── Handles ──────────────────────────────────────────────────────────

    pub fn object(&mut self, handle: u64) -> Result<Object> {
        let pid = self.pid;
        match handle {
            u64::MAX => return Ok(Object::Process(pid)),
            0xFFFF_FFFF_FFFF_FFFE => {
                let tid = self.tid;
                return Ok(Object::Thread(tid, self.thread()?.exit.clone().unwrap_or_default()));
            }
            _ => {}
        }
        match self.p()?.fds.get(&fd_of(handle)) {
            Some(fd) => Ok(fd.object.clone()),
            None => fail(INVALID_HANDLE),
        }
    }

    pub fn install(&mut self, object: Object) -> Result<u64> {
        match self.w.install(self.pid, files::Fd::new(object), 3) {
            Some(fd) => Ok(handle(fd)),
            None => fail(4),
        }
    }

    pub fn close(&mut self, fd: i32) -> Result<()> {
        let Some(fd) = self.p()?.fds.remove(&fd) else { return fail(INVALID_HANDLE) };
        Ok(self.w.release(self.h, fd.object)?)
    }

    // ── Waiting ──────────────────────────────────────────────────────────

    /// Wait for something to happen, or until the time is up; then `Ok`.
    pub fn wait_ms(&mut self, ms: u32) -> Result<()> {
        if ms == u32::MAX {
            return Err(Stop::Wait(None));
        }
        let now = self.h.now();
        let until = self.w.until(self.tid, now, u64::from(ms) * 1_000_000);
        if now >= until { Ok(()) } else { Err(Stop::Wait(Some(until))) }
    }

    // ── Calls into the program ───────────────────────────────────────────

    /// Call one of the program's functions.  When it returns, `what` says how
    /// to go on.
    pub fn enter(&mut self, function: u64, args: &[u64], what: What) -> Result<u64> {
        let r = self.regs()?;
        let (rsp, rip) = (r.rsp, r.rip);
        let new = (rsp.wrapping_sub(0x40) & !15).wrapping_sub(8);
        let mut args4 = [0; 4];
        args4[..args.len()].copy_from_slice(args);
        [r.rcx, r.rdx, r.r8, r.r9] = args4;
        r.rsp = new;
        r.rip = function;
        r.rflags &= !0x400;
        self.mem()?.put_u64(new, RETURN)?;
        let frames = &mut self.thread()?.frames;
        frames.push(Frame { rsp, rip, what });
        if frames.len() > 256 {
            return Err(Stop::Fault);
        }
        Err(Stop::Kept)
    }

    pub fn enter_all(&mut self, queue: VecDeque<Call>, check: bool, then: Then) -> Result<u64> {
        self.proceed(queue, check, then)
    }

    fn proceed(&mut self, mut queue: VecDeque<Call>, check: bool, then: Then) -> Result<u64> {
        match queue.pop_front() {
            Some((function, args)) => self.enter(function, &args, What::Calls { queue, check, then }),
            None => match then {
                Then::Return(v) => Ok(v),
                Then::Enter(function, arg) => self.enter(function, &[arg], What::Thread),
                Then::ExitThread(code) => {
                    self.w.end_task(self.h, self.tid, i64::from(code) << 8);
                    Err(Stop::Kept)
                }
                Then::ExitProcess(code) => {
                    crt::flush_all(self)?;
                    self.w.end_process(self.h, self.pid, i64::from(code) << 8);
                    Err(Stop::Kept)
                }
            },
        }
    }

    /// A function of the program has returned.
    fn returned(&mut self, value: u64) -> Result<u64> {
        let Some(frame) = self.thread()?.frames.pop() else { return Err(Stop::Fault) };
        let r = self.regs()?;
        (r.rsp, r.rip) = (frame.rsp, frame.rip);
        match frame.what {
            What::Thread => self.exit_thread(value as u32),
            What::Calls { check: true, .. } if value as u32 != 0 => Ok(value & 0xFFFF_FFFF),
            What::Calls { queue, check, then } => self.proceed(queue, check, then),
            What::Sort(sort) => crt::sorted(self, sort, value as i32),
            What::Once(flag, context) => {
                let done = value as u32 != 0;
                let v = if context != 0 && done { self.mem()?.u64(context)? } else { 0 };
                self.mem()?.put_u64(flag, if done { v & !3 | 2 } else { 0 })?;
                self.w.events += 1;
                Ok(u64::from(done))
            }
            What::Raise(raise) => seh::raise_goes_on(self, raise, value as i32),
            What::Unwind(unwind) => seh::unwind_goes_on(self, unwind),
            What::Scope(scope) => seh::scope_goes_on(self, scope, value as i32),
        }
    }

    pub fn exit_thread(&mut self, code: u32) -> Result<u64> {
        let (pid, teb) = (self.pid, self.thread()?.teb);
        if self.w.tasks.values().filter(|t| t.pid == pid).count() == 1 {
            return self.exit_process(code);
        }
        let p = self.p()?;
        let mut queue = VecDeque::new();
        for (slot, destructor) in p.win.fls.clone() {
            let v = p.mem.u64(teb + TEB_TLS + 8 * u64::from(slot))?;
            if v != 0 && destructor != 0 {
                queue.push_back((destructor, [v, 0, 0]));
            }
        }
        queue.extend(notices(p, (0..p.win.modules.len()).rev(), THREAD_DETACH));
        self.enter_all(queue, false, Then::ExitThread(code))
    }

    /// Ends the program after what it registered with `atexit`.
    pub fn exit_process(&mut self, code: u32) -> Result<u64> {
        let state = self.state()?;
        let queue = if core::mem::replace(&mut state.ending, true) { Vec::new() } else { core::mem::take(&mut state.at_exit) };
        let queue = queue.into_iter().rev().map(|f| (f, [0; 3])).collect();
        self.enter_all(queue, false, Then::ExitProcess(code))
    }

    pub fn create_thread(&mut self, function: u64, arg: u64, stack: u64, suspended: bool) -> Result<(u64, Tid)> {
        if self.w.is_crowded() {
            return fail(NOT_ENOUGH_MEMORY);
        }
        let (tid, pid) = (self.w.fresh_id(), self.pid);
        let p = self.p()?;
        let stack = if stack == 0 { 1 << 20 } else { stack.clamp(1 << 16, 64 << 20) };
        let made = new_thread(p, pid, tid, stack);
        let queue = notices(p, 0..p.win.modules.len(), THREAD_ATTACH);
        let Some((regs, mut thread)) = made else { return fail(NOT_ENOUGH_MEMORY) };
        let what = What::Calls { queue, check: false, then: Then::Enter(function, arg) };
        thread.frames.push(Frame { rsp: regs.rsp, rip: 0, what });
        thread.suspended = suspended.into();
        let object = Object::Thread(tid, thread.exit.clone().unwrap_or_default());
        self.w.add_task(tid, pid, regs, thread);
        Ok((self.install(object)?, tid))
    }

    /// Modules that were just loaded get their variables in every thread, and
    /// are told that they are there.
    pub fn attach(&mut self, order: &[usize], result: u64) -> Result<u64> {
        let pid = self.pid;
        let tebs: Vec<u64> = self.w.tasks.values().filter(|t| t.pid == pid).map(|t| t.win.teb).collect();
        let p = self.p()?;
        for teb in tebs {
            let list = p.mem.u64(teb + 0x58)?;
            for &i in order {
                fill_tls(p, list, i).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?;
            }
        }
        let queue = notices(p, order.iter().copied(), PROCESS_ATTACH);
        self.enter_all(queue, false, Then::Return(result))
    }

    pub fn tls_slot(&mut self, i: u32) -> Result<u64> {
        if i >= TLS_SLOTS {
            return fail(INVALID_PARAMETER);
        }
        Ok(self.thread()?.teb + TEB_TLS + 8 * u64::from(i))
    }

    pub fn new_tls(&mut self, destructor: Option<u64>) -> Result<u64> {
        let state = self.state()?;
        let Some(slot) = (0..TLS_SLOTS).find(|i| !state.tls.contains(i)) else { return Err(Stop::Error(259, 0xFFFF_FFFF)) };
        state.tls.insert(slot);
        if let Some(f) = destructor {
            state.fls.insert(slot, f);
        }
        let pid = self.pid;
        let tebs: Vec<u64> = self.w.tasks.values().filter(|t| t.pid == pid).map(|t| t.win.teb).collect();
        for teb in tebs {
            self.mem()?.put_u64(teb + TEB_TLS + 8 * u64::from(slot), 0)?;
        }
        Ok(slot.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_survive() {
        for args in [&["a", "b c", ""][..], &["say \"hi\"", "c:\\x y\\", "\\\\\"q"]] {
            let mut line = String::new();
            for a in args {
                quote(&mut line, a);
                line.push(' ');
            }
            assert_eq!(split(&line), args, "{line}");
        }
    }

    #[test]
    fn names_are_unique() {
        let mut seen = BTreeSet::new();
        for name in names() {
            assert!(seen.insert(name), "{name} twice");
        }
        assert!(16 * (seen.len() as u64 + 1) < MISSING - SYSTEM);
    }

    #[test]
    fn paths_translate() {
        assert_eq!(plain_path(r"C:\a\b"), "/a/b");
        assert_eq!(plain_path(r"\\?\C:\a"), "/a");
        assert_eq!(plain_path(r"a\..\b"), "a/../b");
        assert_eq!(dos_path("/home/x"), r"C:\home\x");
    }
}
