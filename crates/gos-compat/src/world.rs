//! Processes, their tasks (threads), and the terminals they run in.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Weak;
use alloc::vec::Vec;

use spin::Mutex;

use crate::cpu::{Regs, Trap};
use crate::files::{self, Fd, Host, Inode, Object};
use crate::mem::{Memory, Space, EXEC, READ, TOP, WRITE};
use crate::screen::{Interrupt, Terminal};
use crate::signal::{self, Signals};
use crate::{elf, linux, pe, seh, win, Kind};

pub type Pid = u32;
pub type Tid = u32;

const MAX_PROCESSES: usize = 16;
const MAX_TASKS: usize = 128;
const MAX_SESSIONS: usize = 8;

/// What a system call did with its task.
pub enum Flow {
    /// Go on with this result.
    Done(u64),
    /// Try the same call again when something happens, or at that time.
    Wait(Option<u64>),
    /// The registers are already set, or the task is gone.
    Kept,
}

pub struct Task {
    pub pid: Pid,
    pub regs: Box<Regs>,
    pub wait: Option<Waiting>,
    /// Address of the futex it sleeps on; 0 once woken.
    pub futex: u64,
    /// Word to clear, and wake, when it ends (`CLONE_CHILD_CLEARTID`).
    pub clear_tid: u64,
    pub signals: signal::Mask,
    pub win: win::Thread,
}

#[derive(Clone, Copy, Debug)]
pub struct Waiting {
    pub until: Option<u64>,
    /// `World::events` when it last looked.
    seen: u64,
}

pub struct Process<S> {
    pub parent: Pid,
    pub session: u32,
    pub kind: Kind,
    /// File name of the program.
    pub name: String,
    pub exe: String,
    pub mem: Memory<S>,
    pub fds: BTreeMap<i32, Fd>,
    pub cwd: String,
    /// The one folder it can write in.
    pub home: String,
    /// Wait status in Linux' encoding once it has ended.
    pub status: Option<i64>,
    pub heap: (u64, u64),
    pub umask: u32,
    pub group: Pid,
    pub signals: Signals,
    pub win: win::State,
}

pub struct Session {
    pub name: String,
    pub terminal: Terminal,
    pub root: Pid,
    /// Exit code of the program, once it has ended.
    pub ended: Option<i32>,
    files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: Pid,
    pub parent: Pid,
    pub session: u32,
    pub name: String,
    pub kind: Kind,
    pub threads: usize,
    /// Pages of memory in use.
    pub pages: usize,
}

pub struct World<S> {
    pub(crate) procs: BTreeMap<Pid, Process<S>>,
    pub(crate) tasks: BTreeMap<Tid, Task>,
    pub sessions: BTreeMap<u32, Session>,
    pub(crate) inodes: BTreeMap<String, Weak<Mutex<Inode>>>,
    /// Grows whenever something happens that a waiting task may care about.
    pub(crate) events: u64,
    next_id: u32,
    last: Tid,
    /// Most pages for one program.
    limit: usize,
    /// Grows when a process starts or ends.
    pub changes: u64,
}

pub(crate) struct Program<'a> {
    pub path: &'a str,
    pub args: &'a [String],
    pub env: &'a [String],
}

/// Where a new process belongs.
struct Place {
    parent: Pid,
    session: u32,
    group: Pid,
    home: String,
    cwd: String,
}

fn kind_of<H: Host>(h: &mut H, path: &str) -> Result<Kind, String> {
    let mut start = [0; 4];
    h.read(path, 0, &mut start).ok_or_else(|| format!("找不到程序 {path}"))?;
    Kind::of(&start).ok_or_else(|| format!("{} 不是 Linux 或 Windows 程序", files::name(path)))
}

fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

impl<S: Space> World<S> {
    pub fn new(limit: usize) -> Self {
        World {
            procs: BTreeMap::new(),
            tasks: BTreeMap::new(),
            sessions: BTreeMap::new(),
            inodes: BTreeMap::new(),
            events: 1,
            next_id: 1,
            last: 0,
            limit,
            changes: 1,
        }
    }

    pub(crate) fn fresh_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    pub(crate) fn terminal(&mut self, pid: Pid) -> Option<&mut Terminal> {
        let session = self.procs.get(&pid)?.session;
        self.sessions.get_mut(&session).map(|s| &mut s.terminal)
    }

    pub(crate) fn files_allowed(&self, session: u32) -> bool {
        self.sessions.get(&session).is_some_and(|s| s.files)
    }

    /// Give or take away a session's access to files.
    pub fn allow_files(&mut self, session: u32, allowed: bool) {
        if let Some(s) = self.sessions.get_mut(&session) {
            s.files = allowed;
        }
    }

    pub fn processes(&self) -> impl Iterator<Item = ProcessInfo> + '_ {
        self.procs.iter().filter(|(_, p)| p.status.is_none()).map(|(&pid, p)| ProcessInfo {
            pid,
            parent: p.parent,
            session: p.session,
            name: p.name.clone(),
            kind: p.kind,
            threads: self.tasks.values().filter(|t| t.pid == pid).count(),
            pages: p.mem.resident(),
        })
    }

    /// Start a program in a terminal of its own.  Returns the session.
    pub fn launch<H: Host<Space = S>>(&mut self, h: &mut H, path: &str, args: &[String]) -> Result<u32, String> {
        if self.sessions.len() >= MAX_SESSIONS {
            let done = self.sessions.iter().find(|(_, s)| s.ended.is_some()).map(|(&id, _)| id);
            self.sessions.remove(&done.ok_or("打开的程序太多，请先关闭一个")?);
        }
        let path = files::normalise("/", path);
        let name = files::name(&path).to_string();
        let kind = kind_of(h, &path)?;
        let home = format!("/home/{}", stem(&name));
        let mut all = Vec::from([match kind {
            Kind::Linux => path.clone(),
            Kind::Windows => win::dos_path(&path),
        }]);
        all.extend_from_slice(args);
        let env = match kind {
            Kind::Linux => [
                format!("HOME={home}"),
                "PATH=/apps:/bin:/usr/bin".into(),
                "TERM=xterm-256color".into(),
                "LANG=C.UTF-8".into(),
                format!("COLUMNS={}", crate::COLS),
                format!("LINES={}", crate::ROWS),
                "USER=gos".into(),
                "SHELL=/bin/sh".into(),
            ]
            .to_vec(),
            Kind::Windows => win::environment(&home),
        };
        let session = self.fresh_id();
        let place = Place { parent: 0, session, group: 0, cwd: home.clone(), home };
        let fds = [Object::Terminal, Object::Terminal, Object::Terminal];
        let root = self.create(h, &path, kind, &all, &env, place, fds.into())?;
        let mut terminal = Terminal::new();
        terminal.screen.title = Some(name.clone());
        self.sessions.insert(session, Session { name, terminal, root, ended: None, files: true });
        Ok(session)
    }

    /// Start a program from another one, in the same terminal.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn<H: Host<Space = S>>(
        &mut self,
        h: &mut H,
        parent: Pid,
        path: &str,
        args: Vec<String>,
        env: Vec<String>,
        cwd: String,
        fds: Vec<Object>,
    ) -> Result<Pid, String> {
        let kind = kind_of(h, path)?;
        let p = self.procs.get(&parent).ok_or("no such process")?;
        let place = Place { parent, session: p.session, group: p.group, home: p.home.clone(), cwd };
        self.create(h, path, kind, &args, &env, place, fds)
    }

    #[allow(clippy::too_many_arguments)]
    fn create<H: Host<Space = S>>(
        &mut self,
        h: &mut H,
        path: &str,
        kind: Kind,
        args: &[String],
        env: &[String],
        place: Place,
        fds: Vec<Object>,
    ) -> Result<Pid, String> {
        if self.procs.len() >= MAX_PROCESSES || self.is_crowded() {
            return Err("运行中的进程太多".into());
        }
        let space = h.space().ok_or("内存不足")?;
        let pid = self.fresh_id();
        let process = Process {
            parent: place.parent,
            session: place.session,
            kind,
            name: files::name(path).to_string(),
            exe: path.to_string(),
            mem: Memory::new(space, self.limit),
            fds: (0..).zip(fds.into_iter().map(Fd::new)).collect(),
            cwd: place.cwd,
            home: place.home,
            status: None,
            heap: (0, 0),
            umask: 0o22,
            group: if place.group == 0 { pid } else { place.group },
            signals: Signals::default(),
            win: win::State::default(),
        };
        self.procs.insert(pid, process);
        let program = Program { path, args, env };
        let loaded = match kind {
            Kind::Linux => elf::load(&mut self.procs, h, pid, &program),
            Kind::Windows => pe::load(&mut self.procs, h, pid, &program),
        };
        let (regs, thread) = loaded.inspect_err(|_| drop(self.procs.remove(&pid)))?;
        // Like Linux, the first task has the process's number.
        self.add_task(pid, pid, regs, thread);
        self.changes += 1;
        Ok(pid)
    }

    pub(crate) fn add_task(&mut self, tid: Tid, pid: Pid, regs: Regs, win: win::Thread) {
        self.tasks.insert(
            tid,
            Task { pid, regs: Box::new(regs), wait: None, futex: 0, clear_tid: 0, signals: Default::default(), win },
        );
    }

    /// A copy of a process, with no tasks yet.
    pub(crate) fn duplicate<H: Host<Space = S>>(&mut self, h: &mut H, pid: Pid) -> Option<Pid> {
        if self.procs.len() >= MAX_PROCESSES || self.is_crowded() {
            return None;
        }
        let space = h.space()?;
        let id = self.fresh_id();
        let p = self.procs.get_mut(&pid)?;
        let copy = Process {
            parent: pid,
            session: p.session,
            kind: p.kind,
            name: p.name.clone(),
            exe: p.exe.clone(),
            mem: p.mem.copy_to(space)?,
            fds: p.fds.clone(),
            cwd: p.cwd.clone(),
            home: p.home.clone(),
            status: None,
            heap: p.heap,
            umask: p.umask,
            group: p.group,
            signals: p.signals.clone(),
            win: win::State::default(),
        };
        self.procs.insert(id, copy);
        self.changes += 1;
        Some(id)
    }

    pub(crate) fn is_crowded(&self) -> bool {
        self.tasks.len() >= MAX_TASKS
    }

    /// Replace a process's program, keeping its number and open files.
    pub(crate) fn replace<H: Host<Space = S>>(&mut self, h: &mut H, tid: Tid, program: &Program) -> Result<(), String> {
        let pid = self.tasks.get(&tid).map(|t| t.pid).ok_or("no such task")?;
        let space = h.space().ok_or("内存不足")?;
        // Load next to the old image, which stays intact if this fails.
        let trial = self.fresh_id();
        let p = self.procs.get(&pid).ok_or("no such process")?;
        let next = Process {
            parent: p.parent,
            session: p.session,
            kind: Kind::Linux,
            name: files::name(program.path).to_string(),
            exe: program.path.to_string(),
            mem: Memory::new(space, self.limit),
            fds: BTreeMap::new(),
            cwd: p.cwd.clone(),
            home: p.home.clone(),
            status: None,
            heap: (0, 0),
            umask: p.umask,
            group: p.group,
            signals: p.signals.for_new_program(),
            win: win::State::default(),
        };
        self.procs.insert(trial, next);
        let loaded = elf::load(&mut self.procs, h, trial, program);
        let next = self.procs.remove(&trial).ok_or("no such process")?;
        let (regs, thread) = loaded?;
        self.tasks.retain(|&t, task| t == tid || task.pid != pid);
        let mut old = self.procs.insert(pid, next).ok_or("no such process")?;
        old.mem.clear();
        for (n, fd) in core::mem::take(&mut old.fds) {
            if fd.close_on_exec {
                let _ = self.release(h, fd.object);
            } else if let Some(p) = self.procs.get_mut(&pid) {
                p.fds.insert(n, fd);
            }
        }
        // The program goes on as the process's first task.
        let blocked = self.tasks.remove(&tid).map_or(0, |t| t.signals.blocked);
        self.add_task(pid, pid, regs, thread);
        if let Some(task) = self.tasks.get_mut(&pid) {
            task.signals.blocked = blocked;
        }
        self.changes += 1;
        Ok(())
    }

    /// End one task.  The last one takes its process with it.
    pub(crate) fn end_task<H: Host<Space = S>>(&mut self, h: &mut H, tid: Tid, status: i64) {
        let Some(task) = self.tasks.remove(&tid) else { return };
        self.events += 1;
        if task.clear_tid != 0 {
            if let Some(p) = self.procs.get_mut(&task.pid) {
                let _ = p.mem.put_u32(task.clear_tid, 0);
            }
            self.wake(task.pid, task.clear_tid, usize::MAX);
        }
        if let Some(exit) = &task.win.exit {
            *exit.lock() = Some((status >> 8) as u32);
        }
        if !self.tasks.values().any(|t| t.pid == task.pid) {
            self.end_process(h, task.pid, status);
        }
    }

    pub(crate) fn end_process<H: Host<Space = S>>(&mut self, h: &mut H, pid: Pid, status: i64) {
        let Some(p) = self.procs.get_mut(&pid).filter(|p| p.status.is_none()) else { return };
        p.status = Some(status);
        p.mem.clear();
        let (parent, session, fds) = (p.parent, p.session, core::mem::take(&mut p.fds));
        let mut lost = false;
        for (_, fd) in fds {
            lost |= self.release(h, fd.object).is_err();
        }
        self.tasks.retain(|_, t| t.pid != pid);
        // Children lose their parent; those that have ended can go.
        for p in self.procs.values_mut().filter(|p| p.parent == pid) {
            p.parent = 0;
        }
        self.procs.retain(|_, p| p.parent != 0 || p.status.is_none());
        self.events += 1;
        self.changes += 1;
        if lost {
            self.report(session, "文件没有保存：存储空间已满或文件过大");
        }
        if self.sessions.get(&session).is_some_and(|s| s.root == pid && s.ended.is_none()) {
            self.end_session(h, session, status);
        } else if self.procs.get(&parent).is_some() {
            self.signal(parent, signal::CHILD);
        }
    }

    /// The program is over; what it left running goes with it.
    fn end_session<H: Host<Space = S>>(&mut self, h: &mut H, id: u32, status: i64) {
        let code = match self.sessions.get_mut(&id) {
            Some(s) if status & 0x7F != 0 => *s.ended.insert(128 + (status & 0x7F) as i32),
            Some(s) => *s.ended.insert((status >> 8) as i32),
            None => return,
        };
        let rest: Vec<Pid> = self.procs.iter().filter(|(_, p)| p.session == id && p.status.is_none()).map(|(&pid, _)| pid).collect();
        for pid in rest {
            self.end_process(h, pid, signal::KILL.into());
        }
        self.procs.retain(|_, p| p.session != id);
        if let Some(s) = self.sessions.get_mut(&id) {
            if s.terminal.screen.position().1 != 0 {
                s.terminal.screen.write(b"\r\n");
            }
            s.terminal.screen.set_attribute(8);
            let line = format!("[{} 已结束，返回值 {}]\r\n", s.name, code);
            s.terminal.screen.write(line.as_bytes());
        }
    }

    /// Tell the user something about a program, in its own terminal.
    pub(crate) fn report(&mut self, session: u32, text: &str) {
        if let Some(s) = self.sessions.get_mut(&session) {
            if s.terminal.screen.position().1 != 0 {
                s.terminal.write(b"\n");
            }
            s.terminal.write(format!("\x1B[91m{text}\x1B[0m\n").as_bytes());
        }
    }

    /// End a program and close its terminal.
    pub fn close<H: Host<Space = S>>(&mut self, h: &mut H, session: u32) {
        self.stop(h, session);
        self.sessions.remove(&session);
    }

    pub fn stop<H: Host<Space = S>>(&mut self, h: &mut H, session: u32) {
        if let Some(root) = self.sessions.get(&session).filter(|s| s.ended.is_none()).map(|s| s.root) {
            self.end_process(h, root, signal::KILL.into());
        }
    }

    /// End one process.  A Linux program can be asked first.
    pub fn end<H: Host<Space = S>>(&mut self, h: &mut H, pid: Pid, ask: bool) {
        match self.procs.get(&pid).map(|p| p.kind) {
            Some(Kind::Linux) if !ask => self.end_process(h, pid, signal::KILL.into()),
            Some(Kind::Linux) => self.signal(pid, signal::TERMINATE),
            Some(Kind::Windows) => self.end_process(h, pid, 1 << 8),
            None => {}
        }
    }

    /// A key typed into a program's terminal.
    pub fn press<H: Host<Space = S>>(&mut self, h: &mut H, session: u32, press: gos_protocol::keys::KeyPress) {
        let Some(s) = self.sessions.get_mut(&session).filter(|s| s.ended.is_none()) else { return };
        let interrupt = s.terminal.press(press);
        self.events += 1;
        let signal = match interrupt {
            Some(Interrupt::Stop) => signal::INTERRUPT,
            Some(Interrupt::Quit) => signal::QUIT,
            None => return,
        };
        let members: Vec<Pid> = self.procs.iter().filter(|(_, p)| p.session == session && p.status.is_none()).map(|(&p, _)| p).collect();
        for pid in members {
            if self.procs.get(&pid).is_some_and(|p| p.kind == Kind::Windows) {
                self.end_process(h, pid, 0x3A << 8);
            } else {
                self.signal(pid, signal);
            }
        }
    }

    pub fn paste(&mut self, session: u32, text: &str) {
        if let Some(s) = self.sessions.get_mut(&session).filter(|s| s.ended.is_none()) {
            s.terminal.paste(text);
            self.events += 1;
        }
    }

    /// Wake up to `count` tasks sleeping on the futex at `address`.
    pub(crate) fn wake(&mut self, pid: Pid, address: u64, count: usize) -> u64 {
        let mut woken = 0;
        for task in self.tasks.values_mut().filter(|t| t.pid == pid && t.futex == address && address != 0) {
            if woken == count {
                break;
            }
            task.futex = 0;
            woken += 1;
        }
        self.events += 1;
        woken as u64
    }

    /// End of a wait of `timeout` nanoseconds.  A call that is tried again
    /// keeps the end it had the first time.
    pub(crate) fn until(&self, tid: Tid, now: u64, timeout: u64) -> u64 {
        match self.tasks.get(&tid).and_then(|t| t.wait) {
            Some(Waiting { until: Some(until), .. }) => until,
            _ => now.saturating_add(timeout),
        }
    }

    pub(crate) fn is_waiting(&self, tid: Tid) -> bool {
        self.tasks.get(&tid).is_some_and(|t| t.wait.is_some())
    }

    // ── Running ──────────────────────────────────────────────────────────

    /// Pick the next task that can run.
    pub fn next<H: Host<Space = S>>(&mut self, h: &mut H) -> Option<Tid> {
        let order: Vec<Tid> =
            self.tasks.range(self.last + 1..).chain(self.tasks.range(..=self.last)).map(|(&tid, _)| tid).collect();
        for tid in order {
            let now = h.now();
            let Some(task) = self.tasks.get(&tid).filter(|t| t.win.suspended == 0) else { continue };
            if let Some(wait) = task.wait {
                let interrupted = signal::pending(self, tid);
                if !interrupted && wait.seen == self.events && wait.until.is_none_or(|t| now < t) {
                    continue;
                }
                if interrupted {
                    signal::interrupt(self, tid);
                } else {
                    self.call(h, tid);
                }
            }
            if !signal::deliver(self, h, tid) {
                continue;
            }
            // The CPU would fault inside the kernel on the way there.
            if let Some(rip) = self.tasks.get(&tid).map(|t| t.regs.rip).filter(|&rip| rip >= TOP) {
                self.fault(h, tid, 14, 20, rip);
                continue;
            }
            if self.tasks.get(&tid).is_some_and(|t| t.wait.is_none()) {
                self.last = tid;
                let pid = self.tasks.get(&tid)?.pid;
                if let Some(p) = self.procs.get_mut(&pid).filter(|p| p.kind == Kind::Windows) {
                    win::tick(p, h);
                }
                return Some(tid);
            }
        }
        None
    }

    /// When the earliest sleeper wants to run again.
    pub fn next_alarm(&self) -> Option<u64> {
        self.tasks.values().filter_map(|t| t.wait?.until).min()
    }

    /// Registers and address space to run a task with.
    pub fn context(&mut self, tid: Tid) -> Option<(&mut Regs, &mut S)> {
        let task = self.tasks.get_mut(&tid)?;
        let p = self.procs.get_mut(&task.pid)?;
        Some((&mut task.regs, &mut p.mem.space))
    }

    /// Deal with whatever made a task stop.
    pub fn trap<H: Host<Space = S>>(&mut self, h: &mut H, tid: Tid, trap: Trap) {
        match trap {
            Trap::Syscall => self.call(h, tid),
            Trap::Interrupt => {}
            Trap::Fault { vector, error, address } => self.fault(h, tid, vector, error, address),
        }
    }

    fn call<H: Host<Space = S>>(&mut self, h: &mut H, tid: Tid) {
        let Some(task) = self.tasks.get(&tid) else { return };
        let Some(kind) = self.procs.get(&task.pid).map(|p| p.kind) else { return };
        let seen = self.events;
        let flow = match kind {
            Kind::Linux => linux::call(self, h, tid),
            Kind::Windows => win::call(self, h, tid),
        };
        let Some(task) = self.tasks.get_mut(&tid) else { return };
        match flow {
            Flow::Done(value) => {
                task.regs.rax = value;
                task.wait = None;
            }
            Flow::Wait(until) => task.wait = Some(Waiting { until, seen }),
            Flow::Kept => task.wait = None,
        }
    }

    fn fault<H: Host<Space = S>>(&mut self, h: &mut H, tid: Tid, vector: u8, error: u64, address: u64) {
        const PAGE_FAULT: u8 = 14;
        let Some(task) = self.tasks.get(&tid) else { return };
        let (pid, rip) = (task.pid, task.regs.rip);
        let Some(p) = self.procs.get_mut(&pid) else { return };
        let need = if error & 16 != 0 { EXEC } else if error & 2 != 0 { WRITE } else { READ };
        if vector == PAGE_FAULT && p.mem.fault(address, need) {
            return;
        }
        let (session, kind) = (p.session, p.kind);
        let (what, signal, code) = match vector {
            0 => ("除以零", signal::ARITHMETIC, 0xC000_0094),
            3 => ("断点", signal::TRAP, 0x8000_0003),
            6 => ("CPU 不支持的指令", signal::ILLEGAL, 0xC000_001D),
            16 | 19 => ("浮点错误", signal::ARITHMETIC, 0xC000_0090),
            PAGE_FAULT if p.mem.is_full() => ("超出沙盒的内存上限", signal::KILL, 0xC000_0017),
            _ => ("访问了无效的内存", signal::SEGMENT, 0xC000_0005u32),
        };
        if kind == Kind::Linux && signal::handled(self, tid, signal) {
            signal::raise(self, tid, signal, Some(address));
            return;
        }
        if kind == Kind::Windows {
            let access = if need == EXEC { 8 } else { u64::from(need == WRITE) };
            let values = if vector == PAGE_FAULT { &[access, address][..] } else { &[] };
            if seh::fault(self, h, tid, code, values) {
                return;
            }
        }
        self.report(session, &format!("程序出错：{what}（指令 {rip:#x}，地址 {address:#x}）"));
        self.end_process(h, pid, if kind == Kind::Linux { signal.into() } else { i64::from(code) << 8 });
    }
}
