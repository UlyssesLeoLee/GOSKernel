//! Runs sandboxed programs on a Linux host.
//!
//! Every address space is a child process under `ptrace`.  The child never
//! gets to make a system call of its own: each one stops it and is answered by
//! `gos-compat`, just as in the kernel.  The part of the address space that
//! `gos-compat` uses is free in a position-independent host process.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use gos_compat::{FileError, Host, Regs, Space, Stat, Trap, World, EXEC, PAGE, READ, TOP, WRITE};

const POOL: usize = 96 << 20;
/// `NT_X86_XSTATE`
const X86_XSTATE: u64 = 0x202;
/// Places in the `xsave` area.
const HEADER: usize = 512;
const YMM: usize = 576;

std::arch::global_asm!(".globl gate", "gate:", "syscall", "int3");
extern "C" {
    fn gate();
}

/// One address space.
pub struct Child {
    pid: i32,
    fd: i32,
    pool: *mut u8,
    free: Vec<usize>,
    next: usize,
    pages: HashMap<u64, usize>,
}

fn protection(access: u8) -> u64 {
    [(READ, libc::PROT_READ), (WRITE, libc::PROT_WRITE), (EXEC, libc::PROT_EXEC)]
        .iter()
        .filter(|(bit, _)| access & bit != 0)
        .fold(0, |a, (_, b)| a | *b as u64)
}

fn check(result: i64, what: &str) -> i64 {
    assert!(result != -1, "{what}: {}", std::io::Error::last_os_error());
    result
}

impl Child {
    fn new() -> Self {
        unsafe {
            let fd = libc::memfd_create(c"space".as_ptr(), 0);
            check(fd.into(), "memfd_create");
            check(libc::ftruncate(fd, POOL as i64).into(), "ftruncate");
            let shared = libc::PROT_READ | libc::PROT_WRITE;
            let pool = libc::mmap(ptr::null_mut(), POOL, shared, libc::MAP_SHARED, fd, 0);
            assert!(pool != libc::MAP_FAILED);
            let pid = libc::fork();
            check(pid.into(), "fork");
            if pid == 0 {
                libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0);
                libc::raise(libc::SIGSTOP);
                libc::_exit(1);
            }
            let mut status = 0;
            check(libc::waitpid(pid, &mut status, 0).into(), "waitpid");
            assert!(libc::WIFSTOPPED(status));
            libc::ptrace(libc::PTRACE_SETOPTIONS, pid, 0, libc::PTRACE_O_EXITKILL | libc::PTRACE_O_TRACESYSGOOD);
            Child { pid, fd, pool: pool.cast(), free: Vec::new(), next: 0, pages: HashMap::new() }
        }
    }

    fn registers(&self) -> libc::user_regs_struct {
        unsafe {
            let mut r = std::mem::zeroed();
            check(libc::ptrace(libc::PTRACE_GETREGS, self.pid, 0, &mut r), "GETREGS");
            r
        }
    }

    /// Floating-point registers as `xsave` stores them.
    fn extended(&self) -> Vec<u8> {
        let mut x = vec![0; 16 << 10];
        let mut io = libc::iovec { iov_base: x.as_mut_ptr().cast(), iov_len: x.len() };
        unsafe { check(libc::ptrace(libc::PTRACE_GETREGSET, self.pid, X86_XSTATE, &mut io), "GETREGSET") };
        x.truncate(io.iov_len);
        x
    }

    /// Make the child do a system call.
    fn call(&mut self, number: i64, a: [u64; 6]) {
        unsafe {
            let mut r = self.registers();
            r.rip = gate as *const () as u64;
            (r.rax, r.orig_rax) = (number as u64, u64::MAX);
            (r.rdi, r.rsi, r.rdx, r.r10, r.r8, r.r9) = (a[0], a[1], a[2], a[3], a[4], a[5]);
            check(libc::ptrace(libc::PTRACE_SETREGS, self.pid, 0, &r), "SETREGS");
            let mut status = 0;
            loop {
                check(libc::ptrace(libc::PTRACE_CONT, self.pid, 0, 0), "CONT");
                check(libc::waitpid(self.pid, &mut status, 0).into(), "waitpid");
                // `stop_signal` may have left one behind.
                if libc::WSTOPSIG(status) != libc::SIGCONT {
                    break;
                }
            }
            assert_eq!(libc::WSTOPSIG(status), libc::SIGTRAP);
            let result = self.registers().rax as i64;
            assert!(!(-4095..0).contains(&result), "call {number} {a:x?}: {result}");
        }
    }

    fn at(&mut self, index: usize) -> &mut [u8; PAGE as usize] {
        unsafe { &mut *self.pool.add(index * PAGE as usize).cast() }
    }

    fn stop_signal(&self, timeout: Duration) -> i32 {
        let (start, mut asked, mut status) = (Instant::now(), false, 0);
        loop {
            match unsafe { libc::waitpid(self.pid, &mut status, if asked { 0 } else { libc::WNOHANG }) } {
                0 if start.elapsed() > timeout => {
                    asked = true;
                    unsafe { libc::kill(self.pid, libc::SIGSTOP) };
                }
                0 => std::hint::spin_loop(),
                _ => break,
            }
        }
        assert!(libc::WIFSTOPPED(status), "the child is gone: {status:#x}");
        let signal = libc::WSTOPSIG(status);
        if asked && signal != libc::SIGSTOP {
            // It stopped for another reason first; take the stop out of the way.
            unsafe { libc::ptrace(libc::PTRACE_SETOPTIONS, self.pid, 0, libc::PTRACE_O_EXITKILL | libc::PTRACE_O_TRACESYSGOOD) };
            unsafe { libc::kill(self.pid, libc::SIGCONT) };
        }
        signal
    }

    pub fn run(&mut self, regs: &mut Regs) -> Trap {
        unsafe {
            let mut r = self.registers();
            macro_rules! each { ($do:ident) => { $do!(rax rcx rdx rbx rsp rbp rsi rdi r8 r9 r10 r11 r12 r13 r14 r15 rip) } }
            macro_rules! put { ($($f:ident)*) => { $(r.$f = regs.$f;)* } }
            each!(put);
            (r.eflags, r.fs_base, r.gs_base, r.orig_rax) = (regs.rflags, regs.fs, regs.gs, u64::MAX);
            (r.cs, r.ss, r.ds, r.es) = (0x33, 0x2B, 0, 0);
            check(libc::ptrace(libc::PTRACE_SETREGS, self.pid, 0, &r), "SETREGS");
            let mut x = self.extended();
            x[..464].copy_from_slice(&regs.fx[..464]);
            if x.len() >= YMM + 256 {
                x[HEADER] |= 7;
                x[YMM..YMM + 256].copy_from_slice(&regs.ymm);
            }
            let io = libc::iovec { iov_base: x.as_mut_ptr().cast(), iov_len: x.len() };
            check(libc::ptrace(libc::PTRACE_SETREGSET, self.pid, X86_XSTATE, &io), "SETREGSET");
            let signal = loop {
                check(libc::ptrace(libc::PTRACE_SYSEMU, self.pid, 0, 0), "SYSEMU");
                match self.stop_signal(Duration::from_millis(10)) {
                    libc::SIGCONT => {}
                    signal => break signal,
                }
            };
            r = self.registers();
            macro_rules! take { ($($f:ident)*) => { $(regs.$f = r.$f;)* } }
            each!(take);
            (regs.rflags, regs.fs, regs.gs) = (r.eflags, r.fs_base, r.gs_base);
            let x = self.extended();
            regs.fx.copy_from_slice(&x[..512]);
            regs.ymm.fill(0);
            // Without its bit in the header the part is all zeros.
            if x.len() >= YMM + 256 && x[HEADER] & 4 != 0 {
                regs.ymm.copy_from_slice(&x[YMM..YMM + 256]);
            }
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::ptrace(libc::PTRACE_GETSIGINFO, self.pid, 0, &mut info);
            let fault = |vector, error, address| Trap::Fault { vector, error, address };
            match signal {
                s if s == libc::SIGTRAP | 0x80 => {
                    regs.rax = r.orig_rax;
                    Trap::Syscall
                }
                libc::SIGSTOP => Trap::Interrupt,
                libc::SIGSEGV if info.si_code == 128 => fault(13, 0, 0),
                libc::SIGSEGV | libc::SIGBUS => {
                    let address = info.si_addr() as u64;
                    let present = self.pages.contains_key(&(address & !(PAGE - 1)));
                    // The host does not say what kind of access it was.
                    fault(14, if address == regs.rip { 20 } else if present { 7 } else { 4 }, address)
                }
                libc::SIGILL => fault(6, 0, 0),
                libc::SIGFPE => fault(if info.si_code == 1 { 0 } else { 19 }, 0, 0),
                libc::SIGTRAP => fault(3, 0, 0),
                other => panic!("signal {other}"),
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
            libc::waitpid(self.pid, ptr::null_mut(), 0);
            libc::munmap(self.pool.cast::<c_void>(), POOL);
            libc::close(self.fd);
        }
    }
}

impl Space for Child {
    fn page(&mut self, va: u64) -> Option<&mut [u8; PAGE as usize]> {
        let index = *self.pages.get(&va)?;
        Some(self.at(index))
    }

    fn map(&mut self, va: u64, access: u8) -> Option<&mut [u8; PAGE as usize]> {
        assert!(va % PAGE == 0 && va < TOP && !self.pages.contains_key(&va), "map {va:#x}");
        let index = self.free.pop().unwrap_or(self.next);
        self.next = self.next.max(index + 1);
        if self.next * PAGE as usize > POOL {
            return None;
        }
        let flags = (libc::MAP_SHARED | libc::MAP_FIXED) as u64;
        self.call(libc::SYS_mmap, [va, PAGE, protection(access), flags, self.fd as u64, index as u64 * PAGE]);
        self.pages.insert(va, index);
        let page = self.at(index);
        page.fill(0);
        Some(page)
    }

    fn protect(&mut self, va: u64, access: u8) {
        self.call(libc::SYS_mprotect, [va, PAGE, protection(access), 0, 0, 0]);
    }

    fn unmap(&mut self, va: u64) {
        self.free.push(self.pages.remove(&va).expect("unmap of a page that is not there"));
        self.call(libc::SYS_munmap, [va, PAGE, 0, 0, 0, 0]);
    }
}

/// Files in memory.
pub struct Disk {
    pub nodes: BTreeMap<String, Option<Vec<u8>>>,
    start: Instant,
    seed: u64,
}

impl Disk {
    fn folder_of(path: &str) -> &str {
        path.rsplit_once('/').map(|(f, _)| f).filter(|f| !f.is_empty()).unwrap_or("/")
    }

    fn describe(&self, path: &str, node: &Option<Vec<u8>>) -> Stat {
        let id = self.nodes.range(..path.to_string()).count() as u64 + 10;
        Stat { folder: node.is_none(), size: node.as_ref().map_or(0, |d| d.len() as u64), time: 1_700_000_000, id }
    }
}

impl Host for Disk {
    type Space = Child;
    fn space(&mut self) -> Option<Child> {
        Some(Child::new())
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_nanos() as u64 + 1_000_000_000
    }
    fn clock(&self) -> u64 {
        1_700_000_000_000_000_000 + self.now()
    }
    fn random(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }
    fn stat(&mut self, path: &str) -> Option<Stat> {
        self.nodes.get(path).map(|n| self.describe(path, n))
    }
    fn list(&mut self, path: &str) -> Option<Vec<(String, Stat)>> {
        self.nodes.get(path)?.is_none().then(|| {
            let within = |p: &&String| p.as_str() != "/" && Self::folder_of(p) == path;
            let name = |p: &String| p.rsplit('/').next().unwrap().to_string();
            self.nodes.iter().filter(|(p, _)| within(p)).map(|(p, n)| (name(p), self.describe(p, n))).collect()
        })
    }
    fn read(&mut self, path: &str, at: u64, out: &mut [u8]) -> Option<usize> {
        let data = self.nodes.get(path)?.as_ref()?;
        let rest = &data[(at as usize).min(data.len())..];
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        Some(n)
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FileError> {
        assert!(self.nodes.get(Self::folder_of(path)).is_some_and(|n| n.is_none()), "no folder for {path}");
        self.nodes.insert(path.into(), Some(data.to_vec()));
        Ok(())
    }
    fn create_folder(&mut self, path: &str) -> Result<(), FileError> {
        assert!(self.nodes.contains_key(Self::folder_of(path)));
        self.nodes.insert(path.into(), None);
        Ok(())
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.nodes.remove(path).map(|_| ()).ok_or(FileError::NotFound)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        let moved: Vec<String> = self.nodes.keys().filter(|p| *p == from || p.starts_with(&format!("{from}/"))).cloned().collect();
        for p in moved {
            let node = self.nodes.remove(&p).unwrap();
            self.nodes.insert(p.replacen(from, to, 1), node);
        }
        Ok(())
    }
}

pub struct Sandbox {
    pub world: World<Child>,
    pub disk: Disk,
    /// Print every trap.
    pub trace: bool,
}

impl Default for Sandbox {
    fn default() -> Self {
        let nodes = ["/", "/apps", "/bin", "/home"].map(|p| (p.to_string(), None)).into();
        let disk = Disk { nodes, start: Instant::now(), seed: 0x1234_5678_9ABC_DEF1 };
        Sandbox { world: World::new(20_000), disk, trace: std::env::var_os("TRACE").is_some() }
    }
}

impl Sandbox {
    pub fn add(&mut self, path: &str, data: &[u8]) {
        self.disk.nodes.insert(path.into(), Some(data.to_vec()));
    }

    pub fn start(&mut self, line: &str) -> u32 {
        let words = gos_compat::words(line);
        let session = self.world.launch(&mut self.disk, &words[0], &words[1..]).unwrap();
        self.world.sessions.get_mut(&session).unwrap().terminal.mirror = Some(Vec::new());
        session
    }

    /// Run until the program ends, waits for a key, or time is up.
    pub fn go(&mut self, session: u32, seconds: u64) {
        let start = Instant::now();
        while self.world.sessions[&session].ended.is_none() {
            if start.elapsed() > Duration::from_secs(seconds) {
                panic!("still running after {seconds} s:\n{}", self.output(session));
            }
            let Some(tid) = self.world.next(&mut self.disk) else {
                match self.world.next_alarm() {
                    Some(_) => std::thread::sleep(Duration::from_micros(200)),
                    None => return,
                }
                continue;
            };
            let (regs, space) = self.world.context(tid).unwrap();
            let trap = space.run(regs);
            if self.trace {
                let r = &regs;
                let name = gos_compat::function_name(r.rax).filter(|_| trap == Trap::Syscall && r.gs != 0).unwrap_or("");
                eprintln!("[{tid}] {trap:x?} {name} rip={:x} rax={:x} ({:x}, {:x}, {:x}, {:x})", r.rip, r.rax, r.rdi, r.rsi, r.rdx, r.r10);
            }
            self.world.trap(&mut self.disk, tid, trap);
            if self.trace && trap == Trap::Syscall {
                if let Some((regs, _)) = self.world.context(tid) {
                    eprintln!("[{tid}]   = {:x}", regs.rax);
                }
            }
        }
    }

    /// Everything the program has printed.
    pub fn output(&self, session: u32) -> String {
        let bytes = self.world.sessions[&session].terminal.mirror.as_deref().unwrap_or(&[]);
        String::from_utf8_lossy(bytes).replace("\r\n", "\n")
    }

    /// Run a command to its end: exit code and output.
    pub fn run(&mut self, line: &str) -> (i32, String) {
        let session = self.start(line);
        self.go(session, 30);
        let code = self.world.sessions[&session].ended.unwrap_or_else(|| panic!("stuck:\n{}", self.output(session)));
        (code, self.output(session))
    }
}
