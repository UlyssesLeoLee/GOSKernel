//! Linux system calls, x86-64 numbers.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spin::Mutex;

use crate::cpu::Regs;
use crate::files::{self, Event, Fd, MAX_FDS, FileError, Host, IoError, Object, OpenMode, Stat};
use crate::mem::{Fault, Memory, Space, EXEC, PAGE, READ, TOP, WRITE};
use crate::signal::{self, Action};
use crate::win;
use crate::world::{Flow, Pid, Process, Program, Tid, World};

/// Error numbers.
const EPERM: i64 = 1;
const ENOENT: i64 = 2;
const ESRCH: i64 = 3;
const E2BIG: i64 = 7;
const ENOEXEC: i64 = 8;
const EBADF: i64 = 9;
const ECHILD: i64 = 10;
const EAGAIN: i64 = 11;
const ENOMEM: i64 = 12;
const EACCES: i64 = 13;
const EFAULT: i64 = 14;
const EEXIST: i64 = 17;
const ENOTDIR: i64 = 20;
const EISDIR: i64 = 21;
const EINVAL: i64 = 22;
const EMFILE: i64 = 24;
const ENOTTY: i64 = 25;
const EFBIG: i64 = 27;
const ENOSPC: i64 = 28;
const ESPIPE: i64 = 29;
const EPIPE: i64 = 32;
const ERANGE: i64 = 34;
const ENAMETOOLONG: i64 = 36;
const ENOSYS: i64 = 38;
const ENOTEMPTY: i64 = 39;
const EAFNOSUPPORT: i64 = 97;
const ETIMEDOUT: i64 = 110;

const SECOND: u64 = 1_000_000_000;
const AT_FDCWD: i32 = -100;

enum Stop {
    Error(i64),
    Wait(Option<u64>),
    Kept,
}

type Result<T> = core::result::Result<T, Stop>;

impl From<Fault> for Stop {
    fn from(_: Fault) -> Self {
        Stop::Error(EFAULT)
    }
}

impl From<FileError> for Stop {
    fn from(e: FileError) -> Self {
        Stop::Error(match e {
            FileError::NotFound => ENOENT,
            FileError::Exists => EEXIST,
            FileError::Denied => EACCES,
            FileError::IsFolder => EISDIR,
            FileError::NotFolder => ENOTDIR,
            FileError::NotEmpty => ENOTEMPTY,
            FileError::TooLarge => EFBIG,
            FileError::NoSpace => ENOSPC,
            FileError::BadName => ENAMETOOLONG,
        })
    }
}

fn error<T>(number: i64) -> Result<T> {
    Err(Stop::Error(number))
}

struct Call<'a, S, H> {
    w: &'a mut World<S>,
    h: &'a mut H,
    tid: Tid,
    pid: Pid,
}

pub(crate) fn call<S: Space, H: Host<Space = S>>(w: &mut World<S>, h: &mut H, tid: Tid) -> Flow {
    let Some(task) = w.tasks.get(&tid) else { return Flow::Kept };
    let r = &task.regs;
    let (number, args, pid) = (r.rax, [r.rdi, r.rsi, r.rdx, r.r10, r.r8, r.r9], task.pid);
    match (Call { w, h, tid, pid }).run(number, args) {
        Ok(v) => Flow::Done(v),
        Err(Stop::Error(e)) => Flow::Done(-e as u64),
        Err(Stop::Wait(until)) => Flow::Wait(until),
        Err(Stop::Kept) => Flow::Kept,
    }
}

/// `O_*` flags.
const O_ACCESS: u32 = 3;
const O_CREAT: u32 = 0o100;
const O_EXCL: u32 = 0o200;
const O_TRUNC: u32 = 0o1000;
const O_APPEND: u32 = 0o2000;
const O_NONBLOCK: u32 = 0o4000;
const O_DIRECTORY: u32 = 0o200000;
const O_CLOEXEC: u32 = 0o2000000;

const POLLIN: u32 = 1;
const POLLOUT: u32 = 4;
const POLLERR: u32 = 8;
const POLLHUP: u32 = 16;
const POLLNVAL: u32 = 32;

impl<S: Space, H: Host<Space = S>> Call<'_, S, H> {
    fn p(&mut self) -> Result<&mut Process<S>> {
        self.w.procs.get_mut(&self.pid).ok_or(Stop::Kept)
    }

    fn mem(&mut self) -> Result<&mut Memory<S>> {
        self.p().map(|p| &mut p.mem)
    }

    fn regs(&mut self) -> Result<&mut Regs> {
        self.w.tasks.get_mut(&self.tid).map(|t| &mut *t.regs).ok_or(Stop::Kept)
    }

    fn fd(&mut self, fd: u64) -> Result<Fd> {
        self.p()?.fds.get(&(fd as i32)).cloned().ok_or(Stop::Error(EBADF))
    }

    fn install(&mut self, fd: Fd, from: i32) -> Result<u64> {
        self.w.install(self.pid, fd, from).map(|n| n as u64).ok_or(Stop::Error(EMFILE))
    }

    fn string(&mut self, at: u64) -> Result<String> {
        Ok(self.mem()?.string(at)?)
    }

    /// Path argument, relative to a folder that is open or the current one.
    fn path_at(&mut self, folder: u64, at: u64) -> Result<String> {
        let path = self.string(at)?;
        if path.is_empty() {
            return error(ENOENT);
        }
        if folder as i32 != AT_FDCWD && !path.starts_with('/') {
            let Object::Folder(open) = self.fd(folder)?.object else { return error(ENOTDIR) };
            let base = open.lock().path.clone();
            return Ok(files::normalise(&base, &path));
        }
        Ok(self.w.path(self.pid, &path))
    }

    fn path(&mut self, at: u64) -> Result<String> {
        self.path_at(AT_FDCWD as u64, at)
    }

    fn time_arg(&mut self, at: u64) -> Result<Option<u64>> {
        if at == 0 {
            return Ok(None);
        }
        let mem = self.mem()?;
        let (s, ns) = (mem.u64(at)?, mem.u64(at + 8)?);
        if s >> 63 != 0 || ns >= SECOND {
            return error(EINVAL);
        }
        Ok(Some(s.saturating_mul(SECOND).saturating_add(ns)))
    }

    /// Wait for something, or until `timeout` has passed; then `Ok`.
    fn wait_for(&mut self, timeout: Option<u64>) -> Result<()> {
        let Some(timeout) = timeout else { return Err(Stop::Wait(None)) };
        let now = self.h.now();
        let until = self.w.until(self.tid, now, timeout);
        if now >= until { Ok(()) } else { Err(Stop::Wait(Some(until))) }
    }

    fn run(&mut self, number: u64, a: [u64; 6]) -> Result<u64> {
        match number {
            0 => self.read(a[0], a[1], a[2], None),
            1 => self.write(a[0], a[1], a[2], None),
            17 => self.read(a[0], a[1], a[2], Some(a[3])),
            18 => self.write(a[0], a[1], a[2], Some(a[3])),
            19 | 20 => self.vector(number == 20, a[0], a[1], a[2]),
            2 => self.open(AT_FDCWD as u64, a[0], a[1] as u32),
            85 => self.open(AT_FDCWD as u64, a[0], O_CREAT | O_TRUNC | 1),
            257 => self.open(a[0], a[1], a[2] as u32),
            3 => self.close(a[0]),
            4 | 6 => {
                let path = self.path(a[0])?;
                self.stat_path(&path, a[1])
            }
            5 => {
                let stat = self.stat_fd(a[0])?;
                self.put_stat(a[1], stat)
            }
            262 => {
                if a[3] & 0x1000 != 0 && self.string(a[1])?.is_empty() {
                    let stat = self.stat_fd(a[0])?;
                    return self.put_stat(a[2], stat);
                }
                let path = self.path_at(a[0], a[1])?;
                self.stat_path(&path, a[2])
            }
            332 => self.statx(a),
            7 => self.poll(a[0], a[1], (a[2] as i32 >= 0).then_some(a[2].wrapping_mul(1_000_000))),
            271 => {
                let timeout = self.time_arg(a[2])?;
                self.poll(a[0], a[1], timeout)
            }
            23 => {
                let timeout = match a[4] {
                    0 => None,
                    at => Some(self.mem()?.u64(at)?.saturating_mul(SECOND).saturating_add(self.mem()?.u64(at + 8)?.saturating_mul(1000))),
                };
                self.select(a, timeout)
            }
            270 => {
                let timeout = self.time_arg(a[4])?;
                self.select(a, timeout)
            }
            8 => self.seek(a[0], a[1] as i64, a[2]),
            9 => self.mmap(a),
            10 => {
                let access = access_of(a[2]);
                self.mem()?.protect(a[0], a[1], access).map(|()| 0).ok_or(Stop::Error(ENOMEM))
            }
            11 => {
                self.mem()?.unmap(a[0], a[1]);
                Ok(0)
            }
            12 => self.brk(a[0]),
            25 => self.mremap(a),
            28 => {
                if a[2] == 4 {
                    self.mem()?.discard(a[0], a[1]);
                }
                Ok(0)
            }
            13 => self.action(a),
            14 => self.mask(a),
            15 => {
                let w = &mut *self.w;
                let (Some(task), Some(p)) = (w.tasks.get_mut(&self.tid), w.procs.get_mut(&self.pid)) else { return Err(Stop::Kept) };
                if signal::leave(&mut p.mem, &mut task.regs, &mut task.signals).is_err() {
                    w.end_process(self.h, self.pid, signal::SEGMENT.into());
                }
                Err(Stop::Kept)
            }
            131 => self.alternate_stack(a[0], a[1]),
            34 => Err(Stop::Wait(None)),
            130 => {
                let mask = self.mem()?.u64(a[0])?;
                self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.signals.blocked = mask;
                Err(Stop::Wait(None))
            }
            62 | 200 | 234 => self.kill(number, a),
            16 => self.ioctl(a[0], a[1] as u32, a[2]),
            21 => self.access(AT_FDCWD as u64, a[0]),
            269 | 439 => self.access(a[0], a[1]),
            22 | 293 => {
                let (reader, writer) = files::pipe();
                let flags = if number == 22 { 0 } else { a[1] as u32 };
                let make = |object| Fd { object, close_on_exec: flags & O_CLOEXEC != 0, nonblock: flags & O_NONBLOCK != 0 };
                let r = self.install(make(Object::Reader(reader)), 0)?;
                let w = self.install(make(Object::Writer(writer)), 0)?;
                self.mem()?.put_u64(a[0], r | w << 32)?;
                Ok(0)
            }
            24 => Ok(0),
            32 => {
                let fd = Fd { close_on_exec: false, ..self.fd(a[0])? };
                self.install(fd, 0)
            }
            33 | 292 => self.dup_to(a[0], a[1], number == 292 && a[2] as u32 & O_CLOEXEC != 0),
            72 => self.fcntl(a[0], a[1], a[2]),
            35 | 230 => {
                let at = if number == 35 { a[0] } else { a[2] };
                let time = self.time_arg(at)?.ok_or(Stop::Error(EFAULT))?;
                let timeout = match number == 230 && a[1] & 1 != 0 {
                    true => time.saturating_sub(self.time(a[0])),
                    false => time,
                };
                self.wait_for(Some(timeout)).map(|()| 0)
            }
            39 | 111 => Ok(if number == 39 { self.pid.into() } else { self.p()?.group.into() }),
            110 => Ok(self.p()?.parent.into()),
            186 => Ok(self.tid.into()),
            56 => self.clone(a),
            57 | 58 => self.clone([17, 0, 0, 0, 0, 0]),
            59 => self.exec(a[0], a[1], a[2]),
            60 => {
                self.w.end_task(self.h, self.tid, ((a[0] & 0xFF) << 8) as i64);
                Err(Stop::Kept)
            }
            231 => {
                self.w.end_process(self.h, self.pid, ((a[0] & 0xFF) << 8) as i64);
                Err(Stop::Kept)
            }
            61 => self.wait(a[0] as i32, a[1], a[2]),
            63 => {
                let mut out = [0u8; 65 * 6];
                for (i, text) in ["Linux", "gos", "6.1.0-gos", "#1 GOS compat", "x86_64", ""].iter().enumerate() {
                    out[65 * i..65 * i + text.len()].copy_from_slice(text.as_bytes());
                }
                Ok(self.mem()?.write(a[0], &out).map(|()| 0)?)
            }
            74 | 75 => {
                if let Object::File(file) = self.fd(a[0])?.object {
                    let inode = file.lock().inode.clone();
                    files::flush(self.h, &inode)?;
                }
                Ok(0)
            }
            76 | 77 => {
                let object = if number == 77 {
                    self.fd(a[0])?.object
                } else {
                    let path = self.path(a[0])?;
                    self.w.open(self.h, self.pid, &path, OpenMode { write: true, ..OpenMode::default() })?
                };
                let Object::File(file) = &object else { return error(EINVAL) };
                files::resize(self.h, &file.lock(), a[1])?;
                self.w.release(self.h, object)?;
                Ok(0)
            }
            217 => self.entries(a[0], a[1], a[2]),
            79 => {
                let mut path = self.p()?.cwd.clone().into_bytes();
                path.push(0);
                if path.len() as u64 > a[1] {
                    return error(ERANGE);
                }
                self.mem()?.write(a[0], &path)?;
                Ok(path.len() as u64)
            }
            80 => {
                let path = self.path(a[0])?;
                if !self.w.stat(self.h, self.pid, &path)?.folder {
                    return error(ENOTDIR);
                }
                self.p()?.cwd = path;
                Ok(0)
            }
            81 => {
                let Object::Folder(open) = self.fd(a[0])?.object else { return error(ENOTDIR) };
                let path = open.lock().path.clone();
                self.p()?.cwd = path;
                Ok(0)
            }
            82 | 264 | 316 => {
                let (from, to) = if number == 82 { (self.path(a[0])?, self.path(a[1])?) } else { (self.path_at(a[0], a[1])?, self.path_at(a[2], a[3])?) };
                self.w.rename(self.h, self.pid, &from, &to)?;
                Ok(0)
            }
            83 | 258 => {
                let path = if number == 83 { self.path(a[0])? } else { self.path_at(a[0], a[1])? };
                self.w.create_folder(self.h, self.pid, &path)?;
                Ok(0)
            }
            84 | 87 | 263 => {
                let path = if number == 263 { self.path_at(a[0], a[1])? } else { self.path(a[0])? };
                self.w.remove(self.h, self.pid, &path, number == 84 || number == 263 && a[2] & 0x200 != 0)?;
                Ok(0)
            }
            89 | 267 => {
                let (at, out, size) = if number == 89 { (a[0], a[1], a[2]) } else { (a[1], a[2], a[3]) };
                let path = self.string(at)?;
                if path != "/proc/self/exe" {
                    let path = self.path_at(if number == 89 { AT_FDCWD as u64 } else { a[0] }, at)?;
                    self.w.stat(self.h, self.pid, &path)?;
                    return error(EINVAL); // there are no links
                }
                let exe = self.p()?.exe.clone();
                let n = exe.len().min(size as usize);
                self.mem()?.write(out, &exe.as_bytes()[..n])?;
                Ok(n as u64)
            }
            // Owners, modes and times are not kept.
            90 | 92 | 94 | 132 | 235 | 260 | 261 | 268 | 280 => Ok(0),
            91 | 93 => self.fd(a[0]).map(|_| 0),
            95 => {
                let p = self.p()?;
                Ok(core::mem::replace(&mut p.umask, a[0] as u32 & 0o777).into())
            }
            96 => {
                let t = self.h.clock();
                if a[0] != 0 {
                    self.put_pair(a[0], t / SECOND, t % SECOND / 1000)?;
                }
                Ok(0)
            }
            201 => {
                let t = self.h.clock() / SECOND;
                if a[0] != 0 {
                    self.mem()?.put_u64(a[0], t)?;
                }
                Ok(t)
            }
            228 => {
                let t = self.time(a[0]);
                self.put_pair(a[1], t / SECOND, t % SECOND)?;
                Ok(0)
            }
            229 => {
                if a[1] != 0 {
                    self.put_pair(a[1], 0, 1)?;
                }
                Ok(0)
            }
            97 | 302 => {
                let (what, old) = if number == 97 { (a[0], a[1]) } else { (a[1], a[3]) };
                if old != 0 {
                    let v = match what {
                        3 => 8 << 20,
                        7 => MAX_FDS as u64,
                        _ => u64::MAX,
                    };
                    self.put_pair(old, v, v)?;
                }
                Ok(0)
            }
            160 => Ok(0),
            98 => {
                self.mem()?.fill(a[1], 144, 0)?;
                let t = self.h.now();
                self.put_pair(a[1], t / SECOND, t % SECOND / 1000)?;
                Ok(0)
            }
            99 => {
                let mem = self.mem()?;
                let (used, total) = (mem.resident() as u64 * PAGE, 256 << 20);
                mem.fill(a[0], 112, 0)?;
                mem.put_u64(a[0] + 32, total)?;
                mem.put_u64(a[0] + 40, total - used.min(total))?;
                mem.put_u32(a[0] + 104, 1)?;
                let up = self.h.now() / SECOND;
                self.mem()?.put_u64(a[0], up)?;
                Ok(0)
            }
            100 => {
                let ticks = self.h.now() / (SECOND / 100);
                if a[0] != 0 {
                    self.put_pair(a[0], ticks, 0)?;
                    self.put_pair(a[0] + 16, 0, 0)?;
                }
                Ok(ticks)
            }
            102 | 104 | 107 | 108 => Ok(1000),
            105 | 106 | 113 | 114 | 117 | 119 => Ok(0),
            115 => Ok(0),
            109 => {
                let (pid, group) = (if a[0] == 0 { self.pid } else { a[0] as u32 }, a[1] as u32);
                self.w.procs.get_mut(&pid).ok_or(Stop::Error(ESRCH))?.group = if group == 0 { pid } else { group };
                Ok(0)
            }
            112 => {
                self.p()?.group = self.pid;
                Ok(self.pid.into())
            }
            121 => {
                let pid = if a[0] == 0 { self.pid } else { a[0] as u32 };
                Ok(self.w.procs.get(&pid).ok_or(Stop::Error(ESRCH))?.group.into())
            }
            124 => {
                let session = self.p()?.session;
                Ok(self.w.sessions.get(&session).map_or(0, |s| s.root.into()))
            }
            137 | 138 => {
                let mem = self.mem()?;
                mem.fill(a[1], 120, 0)?;
                for (i, v) in [0x534F47, PAGE, 768, 384, 384, 4096, 2048].into_iter().enumerate() {
                    mem.put_u64(a[1] + 8 * i as u64, v)?;
                }
                mem.put_u64(a[1] + 64, 96)?;
                Ok(0)
            }
            157 => Ok(0),
            158 => {
                let base = a[1];
                match a[0] {
                    0x1001 | 0x1002 if base >= TOP => return error(EPERM),
                    0x1002 => self.regs()?.fs = base,
                    0x1001 => self.regs()?.gs = base,
                    0x1003 => {
                        let fs = self.regs()?.fs;
                        self.mem()?.put_u64(base, fs)?;
                    }
                    _ => return error(EINVAL),
                }
                Ok(0)
            }
            202 => self.futex(a),
            203 => Ok(0),
            204 => {
                self.mem()?.write(a[2], &[1, 0, 0, 0, 0, 0, 0, 0])?;
                Ok(8)
            }
            218 => {
                self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.clear_tid = a[0];
                Ok(self.tid.into())
            }
            273 | 274 | 324 => Ok(0),
            318 => {
                let bytes: Vec<u8> = (0..a[1].min(1 << 16)).map(|_| self.h.random() as u8).collect();
                self.mem()?.write(a[0], &bytes)?;
                Ok(bytes.len() as u64)
            }
            284 | 290 => {
                let (count, flags) = (a[0] & 0xFFFF_FFFF, if number == 290 { a[1] as u32 } else { 0 });
                let event = Event { count, manual: flags & 1 == 0, max: u64::MAX - 1 };
                let object = Object::Event(Arc::new(Mutex::new(event)));
                self.install(Fd { object, close_on_exec: flags & O_CLOEXEC != 0, nonblock: flags & O_NONBLOCK != 0 }, 0)
            }
            213 | 291 => {
                let fd = Fd { close_on_exec: true, ..Fd::new(Object::Poll(Arc::default())) };
                self.install(fd, 0)
            }
            233 => self.epoll_change(a),
            232 | 281 => self.epoll_wait(a),
            // Sockets: the sandbox has no network.
            41 | 53 => error(EAFNOSUPPORT),
            _ => error(ENOSYS),
        }
    }

    fn time(&self, clock: u64) -> u64 {
        if matches!(clock, 0 | 5) { self.h.clock() } else { self.h.now() }
    }

    fn put_pair(&mut self, at: u64, a: u64, b: u64) -> Result<()> {
        let mem = self.mem()?;
        mem.put_u64(at, a)?;
        Ok(mem.put_u64(at + 8, b)?)
    }

    // ── Descriptors ──────────────────────────────────────────────────────

    fn io<T>(&mut self, fd: &Fd, result: core::result::Result<T, IoError>) -> Result<T> {
        match result {
            Ok(v) => Ok(v),
            Err(IoError::Wait) if fd.nonblock => error(EAGAIN),
            Err(IoError::Wait) => Err(Stop::Wait(None)),
            Err(IoError::Broken) => {
                self.w.signal_task(self.tid, signal::PIPE);
                error(EPIPE)
            }
            Err(IoError::Unsuited) => error(EBADF),
            Err(IoError::File(e)) => Err(e.into()),
        }
    }

    fn get(&mut self, fd: &Fd, max: usize, at: Option<u64>) -> Result<Vec<u8>> {
        if let Object::Event(event) = &fd.object {
            let mut e = event.lock();
            let value = if e.manual { e.count } else { e.count.min(1) };
            e.count -= value;
            drop(e);
            self.w.events += 1;
            return if value > 0 { Ok(value.to_le_bytes().into()) } else { self.io(fd, Err(IoError::Wait)) };
        }
        let result = self.w.read_from(self.h, self.pid, &fd.object, max, at);
        self.io(fd, result)
    }

    fn put(&mut self, fd: &Fd, bytes: &[u8], at: Option<u64>) -> Result<usize> {
        if let Object::Event(event) = &fd.object {
            let value = bytes.get(..8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes).ok_or(Stop::Error(EINVAL))?;
            let mut e = event.lock();
            e.count = e.count.saturating_add(value).min(e.max);
            drop(e);
            self.w.events += 1;
            return Ok(8);
        }
        let result = self.w.write_to(self.h, self.pid, &fd.object, bytes, at);
        self.io(fd, result)
    }

    fn read(&mut self, fd: u64, to: u64, len: u64, at: Option<u64>) -> Result<u64> {
        let fd = self.fd(fd)?;
        let data = self.get(&fd, usize::try_from(len).unwrap_or(usize::MAX), at)?;
        self.mem()?.write(to, &data)?;
        Ok(data.len() as u64)
    }

    fn write(&mut self, fd: u64, from: u64, len: u64, at: Option<u64>) -> Result<u64> {
        let fd = self.fd(fd)?;
        let data = self.mem()?.bytes(from, len.min(1 << 20))?;
        self.put(&fd, &data, at).map(|n| n as u64)
    }

    fn vector(&mut self, write: bool, fd: u64, list: u64, count: u64) -> Result<u64> {
        let fd = self.fd(fd)?;
        let mut parts = Vec::new();
        for i in 0..count.min(1024) {
            let mem = self.mem()?;
            parts.push((mem.u64(list + 16 * i)?, mem.u64(list + 16 * i + 8)?));
        }
        if write {
            let mut data = Vec::new();
            for (at, len) in parts {
                data.extend(self.mem()?.bytes(at, len.min(1 << 20))?);
            }
            return self.put(&fd, &data, None).map(|n| n as u64);
        }
        let room = parts.iter().fold(0u64, |a, p| a.saturating_add(p.1));
        let data = self.get(&fd, room.min(1 << 20) as usize, None)?;
        let mut rest = &data[..];
        for (at, len) in parts {
            let (now, later) = rest.split_at(rest.len().min(len as usize));
            self.mem()?.write(at, now)?;
            rest = later;
        }
        Ok(data.len() as u64)
    }

    fn open(&mut self, folder: u64, path: u64, flags: u32) -> Result<u64> {
        let path = self.path_at(folder, path)?;
        let access = flags & O_ACCESS;
        let mode = OpenMode {
            read: access != 1,
            write: access != 0,
            append: flags & O_APPEND != 0,
            create: flags & O_CREAT != 0,
            exclusive: flags & O_EXCL != 0,
            truncate: flags & O_TRUNC != 0,
        };
        let object = self.w.open(self.h, self.pid, &path, mode)?;
        if flags & O_DIRECTORY != 0 && !matches!(object, Object::Folder(_)) {
            return error(ENOTDIR);
        }
        self.install(Fd { object, close_on_exec: flags & O_CLOEXEC != 0, nonblock: flags & O_NONBLOCK != 0 }, 0)
    }

    fn close(&mut self, fd: u64) -> Result<u64> {
        let fd = self.p()?.fds.remove(&(fd as i32)).ok_or(Stop::Error(EBADF))?;
        self.w.release(self.h, fd.object)?;
        Ok(0)
    }

    fn dup_to(&mut self, from: u64, to: u64, close_on_exec: bool) -> Result<u64> {
        let fd = Fd { close_on_exec, ..self.fd(from)? };
        if !(0..MAX_FDS).contains(&(to as i32)) {
            return error(EBADF);
        }
        if from as i32 != to as i32 {
            if let Some(old) = self.p()?.fds.insert(to as i32, fd) {
                self.w.release(self.h, old.object)?;
            }
        }
        Ok(to)
    }

    fn fcntl(&mut self, n: u64, command: u64, arg: u64) -> Result<u64> {
        let fd = self.fd(n)?;
        match command {
            0 | 1030 => self.install(Fd { close_on_exec: command == 1030, ..fd }, arg as i32),
            1 => Ok(fd.close_on_exec.into()),
            2 | 4 => {
                if let Some(fd) = self.p()?.fds.get_mut(&(n as i32)) {
                    if command == 2 {
                        fd.close_on_exec = arg & 1 != 0;
                    } else {
                        fd.nonblock = arg as u32 & O_NONBLOCK != 0;
                    }
                }
                Ok(0)
            }
            3 => {
                let mode = match &fd.object {
                    Object::File(f) => {
                        let f = f.lock();
                        u32::from(f.writable) + u32::from(f.writable && f.readable) | if f.append { O_APPEND } else { 0 }
                    }
                    Object::Writer(_) => 1,
                    Object::Reader(_) | Object::Folder(_) => 0,
                    _ => 2,
                };
                Ok((mode | if fd.nonblock { O_NONBLOCK } else { 0 }).into())
            }
            5..=7 => Ok(0), // locks: there is nobody to lock out
            _ => error(EINVAL),
        }
    }

    fn seek(&mut self, fd: u64, by: i64, from: u64) -> Result<u64> {
        match self.fd(fd)?.object {
            Object::File(file) => {
                let mut file = file.lock();
                let base = match from {
                    0 => 0,
                    1 => file.at,
                    2 | 4 => files::size_of(&file),
                    3 => return Ok(by as u64),
                    _ => return error(EINVAL),
                };
                let at = (base as i64).checked_add(by).filter(|&at| at >= 0).ok_or(Stop::Error(EINVAL))?;
                file.at = at as u64;
                Ok(file.at)
            }
            Object::Folder(open) => {
                open.lock().next = by.max(0) as usize;
                Ok(by as u64)
            }
            Object::Null | Object::Zero => Ok(0),
            _ => error(ESPIPE),
        }
    }

    fn entries(&mut self, fd: u64, to: u64, room: u64) -> Result<u64> {
        let Object::Folder(open) = self.fd(fd)?.object else { return error(ENOTDIR) };
        let mut open = open.lock();
        let mut out = Vec::new();
        loop {
            let (name, stat) = match open.next {
                0 => (".", Stat { folder: true, id: 1, ..Stat::default() }),
                1 => ("..", Stat { folder: true, id: 1, ..Stat::default() }),
                i => match open.entries.get(i - 2) {
                    Some((name, stat)) => (name.as_str(), *stat),
                    None => break,
                },
            };
            let len = (19 + name.len() + 1).next_multiple_of(8);
            if (out.len() + len) as u64 > room {
                if out.is_empty() {
                    return error(EINVAL);
                }
                break;
            }
            let end = out.len() + len;
            out.extend(stat.id.to_le_bytes());
            out.extend((open.next as u64 + 1).to_le_bytes());
            out.extend((len as u16).to_le_bytes());
            out.push(if stat.folder { 4 } else { 8 });
            out.extend(name.bytes());
            out.resize(end, 0);
            open.next += 1;
        }
        self.mem()?.write(to, &out)?;
        Ok(out.len() as u64)
    }

    fn stat_fd(&mut self, fd: u64) -> Result<(Stat, u32)> {
        const CHARACTER: u32 = 0o020000;
        const PIPE: u32 = 0o010000;
        let plain = |kind| (Stat { id: 5, ..Stat::default() }, kind);
        Ok(match self.fd(fd)?.object {
            Object::File(file) => {
                let file = file.lock();
                let size = files::size_of(&file);
                let path = file.inode.lock().path.clone();
                let stat = self.h.stat(&path).unwrap_or_default();
                (Stat { size, folder: false, ..stat }, 0)
            }
            Object::Folder(open) => {
                let path = open.lock().path.clone();
                (self.w.stat(self.h, self.pid, &path)?, 0)
            }
            Object::Reader(_) | Object::Writer(_) => plain(PIPE),
            _ => plain(CHARACTER),
        })
    }

    fn stat_path(&mut self, path: &str, to: u64) -> Result<u64> {
        let stat = self.w.stat(self.h, self.pid, path)?;
        let kind = if path.starts_with("/dev/") { 0o020000 } else { 0 };
        self.put_stat(to, (stat, kind))
    }

    fn put_stat(&mut self, to: u64, (stat, kind): (Stat, u32)) -> Result<u64> {
        let mut out = [0u8; 144];
        let mut put = |at: usize, v: u64, len: usize| out[at..at + len].copy_from_slice(&v.to_le_bytes()[..len]);
        put(0, 1, 8);
        put(8, stat.id, 8);
        put(16, 1, 8);
        put(24, mode_of(stat, kind).into(), 4);
        put(28, 1000, 4);
        put(32, 1000, 4);
        put(40, if kind == 0o020000 { 0x8801 } else { 0 }, 8);
        put(48, stat.size, 8);
        put(56, PAGE, 8);
        put(64, stat.size.div_ceil(512), 8);
        for at in [72, 88, 104] {
            put(at, stat.time, 8);
        }
        self.mem()?.write(to, &out)?;
        Ok(0)
    }

    fn statx(&mut self, a: [u64; 6]) -> Result<u64> {
        let (stat, kind) = if a[2] & 0x1000 != 0 && self.string(a[1])?.is_empty() {
            self.stat_fd(a[0])?
        } else {
            let path = self.path_at(a[0], a[1])?;
            (self.w.stat(self.h, self.pid, &path)?, if path.starts_with("/dev/") { 0o020000 } else { 0 })
        };
        let mut out = [0u8; 256];
        let mut put = |at: usize, v: u64, len: usize| out[at..at + len].copy_from_slice(&v.to_le_bytes()[..len]);
        put(0, 0x7FF, 4);
        put(4, PAGE, 4);
        put(16, 1, 4);
        put(20, 1000, 4);
        put(24, 1000, 4);
        put(28, mode_of(stat, kind).into(), 2);
        put(32, stat.id, 8);
        put(40, stat.size, 8);
        put(48, stat.size.div_ceil(512), 8);
        for at in [64, 80, 96, 112] {
            put(at, stat.time, 8);
        }
        put(140, 1, 4);
        self.mem()?.write(a[4], &out)?;
        Ok(0)
    }

    fn access(&mut self, folder: u64, path: u64) -> Result<u64> {
        let path = self.path_at(folder, path)?;
        self.w.stat(self.h, self.pid, &path)?;
        Ok(0)
    }

    fn ioctl(&mut self, fd: u64, request: u32, arg: u64) -> Result<u64> {
        let fd = self.fd(fd)?;
        if request == 0x5421 {
            return Ok(0); // FIONBIO on whatever has it
        }
        if !matches!(fd.object, Object::Terminal) {
            return error(ENOTTY);
        }
        let (pid, group) = (self.pid, self.p()?.group);
        let terminal = self.w.terminal(pid).ok_or(Stop::Error(ENOTTY))?;
        match request {
            // TCGETS, TCSETS and its waiting variants.  The second set of numbers,
            // used by newer C libraries, adds the line speeds.
            0x5401 | 0x802C_542A => {
                let mut out = [0u8; 44];
                for (i, v) in [terminal.iflag, terminal.oflag, terminal.cflag, terminal.lflag].into_iter().enumerate() {
                    out[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
                }
                out[17..36].copy_from_slice(&terminal.cc);
                for at in [36, 40] {
                    out[at..at + 4].copy_from_slice(&38400u32.to_le_bytes());
                }
                self.mem()?.write(arg, if request == 0x5401 { &out[..36] } else { &out })?;
            }
            0x5402..=0x5404 | 0x402C_542B..=0x402C_542D => {
                let mut b = [0u8; 36];
                self.mem()?.read(arg, &mut b)?;
                let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                let terminal = self.w.terminal(pid).ok_or(Stop::Error(ENOTTY))?;
                (terminal.iflag, terminal.oflag, terminal.cflag, terminal.lflag) = (word(0), word(4), word(8), word(12));
                terminal.cc.copy_from_slice(&b[17..36]);
                if matches!(request, 0x5404 | 0x402C_542D) {
                    terminal.drop_input();
                }
            }
            0x540B => terminal.drop_input(),
            0x540F => self.mem()?.put_u32(arg, group)?,
            0x5413 => self.mem()?.put_u64(arg, crate::ROWS as u64 | (crate::COLS as u64) << 16)?,
            0x541B => {
                let n = terminal.readable();
                self.mem()?.put_u32(arg, n.into())?;
            }
            0x5409 | 0x540E | 0x5410 | 0x5414 | 0x5422 => {}
            _ => return error(EINVAL),
        }
        Ok(0)
    }

    // ── Waiting for descriptors ──────────────────────────────────────────

    /// The `POLL*` conditions that hold.
    fn conditions(&mut self, fd: i32) -> u32 {
        let Ok(fd) = self.fd(fd as u64) else { return POLLNVAL };
        let (readable, writable, closed) = self.w.ready(self.pid, &fd.object);
        let closed = match (closed, &fd.object) {
            (false, _) => 0,
            (true, Object::Writer(_)) => POLLERR,
            _ => POLLHUP,
        };
        u32::from(readable) * POLLIN | u32::from(writable) * POLLOUT | closed
    }

    fn poll(&mut self, list: u64, count: u64, timeout: Option<u64>) -> Result<u64> {
        let mut ready = 0;
        for i in 0..count.min(MAX_FDS as u64) {
            let at = list + 8 * i;
            let (fd, wanted) = (self.mem()?.u32(at)? as i32, self.mem()?.u16(at + 4)?);
            let found = if fd < 0 { 0 } else { self.conditions(fd) & (u32::from(wanted) | POLLERR | POLLHUP | POLLNVAL) };
            self.mem()?.put_u16(at + 6, found as u16)?;
            ready += u64::from(found != 0);
        }
        if ready == 0 {
            self.wait_for(timeout)?;
        }
        Ok(ready)
    }

    fn select(&mut self, a: [u64; 6], timeout: Option<u64>) -> Result<u64> {
        let count = a[0].min(MAX_FDS as u64) as usize;
        let len = count.div_ceil(64) * 8;
        let mut ready = 0;
        let mut results = Vec::new();
        for (set, wanted) in [(a[1], POLLIN | POLLHUP | POLLERR), (a[2], POLLOUT | POLLERR), (a[3], 0)] {
            if set == 0 {
                continue;
            }
            let asked = self.mem()?.bytes(set, len as u64)?;
            let mut out = asked.clone();
            for fd in 0..count {
                let bit = 1 << (fd % 8);
                if asked[fd / 8] & bit == 0 {
                    continue;
                }
                match self.conditions(fd as i32) {
                    POLLNVAL => return error(EBADF),
                    found if found & wanted != 0 => ready += 1,
                    _ => out[fd / 8] &= !bit,
                }
            }
            results.push((set, out));
        }
        if ready == 0 {
            self.wait_for(timeout)?;
        }
        for (set, out) in results {
            self.mem()?.write(set, &out)?;
        }
        Ok(ready)
    }

    fn epoll_change(&mut self, a: [u64; 6]) -> Result<u64> {
        let Object::Poll(list) = self.fd(a[0])?.object else { return error(EINVAL) };
        if matches!(self.fd(a[2])?.object, Object::File(_) | Object::Folder(_)) {
            return error(EPERM);
        }
        let fd = a[2] as i32;
        let known = list.lock().iter().any(|e| e.0 == fd);
        match (a[1], known) {
            (1, true) => return error(EEXIST),
            (2 | 3, false) => return error(ENOENT),
            _ => {}
        }
        let entry = if a[1] == 2 { None } else { Some((fd, self.mem()?.u32(a[3])?, self.mem()?.u64(a[3] + 4)?)) };
        let mut list = list.lock();
        list.retain(|e| e.0 != fd);
        list.extend(entry);
        Ok(0)
    }

    fn epoll_wait(&mut self, a: [u64; 6]) -> Result<u64> {
        let Object::Poll(list) = self.fd(a[0])?.object else { return error(EINVAL) };
        let entries = list.lock().clone();
        let mut n = 0;
        for (fd, wanted, data) in entries {
            let found = self.conditions(fd);
            let found = if found & POLLNVAL != 0 { 0 } else { found & (wanted | POLLERR | POLLHUP) };
            if found != 0 && n < a[2] {
                self.mem()?.put_u32(a[1] + 12 * n, found)?;
                self.mem()?.put_u64(a[1] + 12 * n + 4, data)?;
                n += 1;
            }
        }
        if n == 0 {
            self.wait_for((a[3] as i32 >= 0).then_some(a[3].wrapping_mul(1_000_000)))?;
        }
        Ok(n)
    }

    // ── Memory ───────────────────────────────────────────────────────────

    fn mmap(&mut self, a: [u64; 6]) -> Result<u64> {
        const SHARED: u64 = 1;
        const FIXED: u64 = 0x10;
        const ANONYMOUS: u64 = 0x20;
        const FIXED_FREE: u64 = 0x10_0000;
        let [hint, len, access, flags, fd, at] = a;
        let len = len.checked_next_multiple_of(PAGE).filter(|&l| l > 0).ok_or(Stop::Error(EINVAL))?;
        let file = if flags & ANONYMOUS != 0 {
            None
        } else {
            let Object::File(file) = self.fd(fd)?.object else { return error(EACCES) };
            // Writing back through memory is not supported.
            if flags & SHARED != 0 && access & 2 != 0 {
                return error(EINVAL);
            }
            Some(file)
        };
        let mem = self.mem()?;
        let start = if flags & (FIXED | FIXED_FREE) != 0 {
            if hint % PAGE != 0 {
                return error(EINVAL);
            }
            if flags & FIXED_FREE != 0 && !mem.is_free(hint, len) {
                return error(EEXIST);
            }
            hint
        } else if hint != 0 && hint % PAGE == 0 && mem.is_free(hint, len) {
            hint
        } else {
            mem.find(len, PAGE).ok_or(Stop::Error(ENOMEM))?
        };
        mem.map(start, len, access_of(access)).ok_or(Stop::Error(ENOMEM))?;
        if let Some(file) = file {
            let inode = file.lock().inode.clone();
            let mut done = 0;
            while done < len {
                let data = files::read_inode(self.h, &inode.lock(), at + done, 1 << 16).ok_or(Stop::Error(EACCES))?;
                if data.is_empty() {
                    break;
                }
                let part = data.len().min((len - done) as usize);
                self.mem()?.poke(start + done, &data[..part]).map_err(|_| Stop::Error(ENOMEM))?;
                done += part as u64;
            }
        }
        Ok(start)
    }

    fn brk(&mut self, to: u64) -> Result<u64> {
        let p = self.p()?;
        let (start, end) = p.heap;
        if to >= start && to < TOP {
            let (old, new) = (end.next_multiple_of(PAGE), to.next_multiple_of(PAGE));
            if new > old {
                if !p.mem.is_free(old, new - old) || p.mem.map(old, new - old, READ | WRITE).is_none() {
                    return Ok(end);
                }
            } else if new < old {
                p.mem.unmap(new, old - new);
            }
            p.heap.1 = to;
        }
        Ok(p.heap.1)
    }

    fn mremap(&mut self, a: [u64; 6]) -> Result<u64> {
        let [old, old_len, new_len, flags, ..] = a;
        let (Some(old_len), Some(new_len)) = (old_len.checked_next_multiple_of(PAGE), new_len.checked_next_multiple_of(PAGE)) else {
            return error(EINVAL);
        };
        let mem = self.mem()?;
        let (_, end, access) = mem.query(old);
        let Some(access) = access.filter(|_| new_len > 0 && old % PAGE == 0) else { return error(EFAULT) };
        if new_len <= old_len {
            mem.unmap(old + new_len, old_len - new_len);
            return Ok(old);
        }
        if end == old.saturating_add(old_len) && mem.is_free(end, new_len - old_len) {
            mem.map(end, new_len - old_len, access).ok_or(Stop::Error(ENOMEM))?;
            return Ok(old);
        }
        if flags & 1 == 0 || flags & 2 != 0 {
            return error(ENOMEM);
        }
        let new = mem.find(new_len, PAGE).ok_or(Stop::Error(ENOMEM))?;
        mem.map(new, new_len, access).ok_or(Stop::Error(ENOMEM))?;
        for at in (0..old_len).step_by(PAGE as usize) {
            let page = mem.bytes(old + at, PAGE)?;
            mem.poke(new + at, &page)?;
        }
        mem.unmap(old, old_len);
        Ok(new)
    }

    // ── Signals ──────────────────────────────────────────────────────────

    fn action(&mut self, a: [u64; 6]) -> Result<u64> {
        let signal = a[0] as u32;
        if !(1..=64).contains(&signal) || a[1] != 0 && matches!(signal, 9 | 19) {
            return error(EINVAL);
        }
        let p = self.p()?;
        let old = p.signals.actions.get(&signal).copied().unwrap_or_default();
        if a[1] != 0 {
            let mut word = |i: u64| p.mem.u64(a[1] + 8 * i);
            let new = Action { handler: word(0)?, flags: word(1)?, restorer: word(2)?, mask: word(3)? };
            p.signals.actions.insert(signal, new);
        }
        if a[2] != 0 {
            for (i, v) in [old.handler, old.flags, old.restorer, old.mask].into_iter().enumerate() {
                p.mem.put_u64(a[2] + 8 * i as u64, v)?;
            }
        }
        Ok(0)
    }

    fn mask(&mut self, a: [u64; 6]) -> Result<u64> {
        let old = self.w.tasks.get(&self.tid).ok_or(Stop::Kept)?.signals.blocked;
        if a[1] != 0 {
            let set = self.mem()?.u64(a[1])?;
            let new = match a[0] {
                0 => old | set,
                1 => old & !set,
                2 => set,
                _ => return error(EINVAL),
            };
            self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.signals.blocked = new;
        }
        if a[2] != 0 {
            self.mem()?.put_u64(a[2], old)?;
        }
        Ok(0)
    }

    fn alternate_stack(&mut self, new: u64, old: u64) -> Result<u64> {
        let (stack, size) = self.w.tasks.get(&self.tid).ok_or(Stop::Kept)?.signals.stack;
        if old != 0 {
            let mem = self.mem()?;
            mem.put_u64(old, stack)?;
            mem.put_u64(old + 8, if size == 0 { 2 } else { 0 })?;
            mem.put_u64(old + 16, size)?;
        }
        if new != 0 {
            let mem = self.mem()?;
            let off = mem.u32(new + 8)? & 2 != 0;
            let stack = if off { (0, 0) } else { (mem.u64(new)?, mem.u64(new + 16)?) };
            self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.signals.stack = stack;
        }
        Ok(0)
    }

    fn kill(&mut self, number: u64, a: [u64; 6]) -> Result<u64> {
        let (target, signal) = match number {
            234 => (a[1], a[2] as u32),
            _ => (a[0], a[1] as u32),
        };
        if signal > 64 {
            return error(EINVAL);
        }
        let session = self.p()?.session;
        if number != 62 {
            let pid = self.w.tasks.get(&(target as u32)).ok_or(Stop::Error(ESRCH))?.pid;
            if self.w.procs.get(&pid).is_none_or(|p| p.session != session) {
                return error(ESRCH);
            }
            if signal > 0 {
                self.w.signal_task(target as u32, signal);
            }
            return Ok(0);
        }
        // Only programs in the same terminal exist for each other.
        let (target, group) = (target as i32, self.p()?.group);
        let chosen: Vec<Pid> = self.w.procs.iter().filter(|(&pid, p)| {
            p.session == session && p.status.is_none() && match target {
                0 => p.group == group,
                -1 => true,
                1.. => pid == target as u32,
                _ => p.group == target.unsigned_abs(),
            }
        }).map(|(&pid, _)| pid).collect();
        if chosen.is_empty() {
            return error(ESRCH);
        }
        for pid in chosen {
            if signal > 0 {
                self.w.signal(pid, signal);
            }
        }
        Ok(0)
    }

    // ── Processes ────────────────────────────────────────────────────────

    fn clone(&mut self, a: [u64; 6]) -> Result<u64> {
        const THREAD: u64 = 0x1_0000;
        const SET_TLS: u64 = 0x8_0000;
        const PARENT_SET: u64 = 0x10_0000;
        const CHILD_CLEAR: u64 = 0x20_0000;
        const CHILD_SET: u64 = 0x100_0000;
        let [flags, stack, parent_tid, child_tid, tls, _] = a;
        if self.w.is_crowded() || flags & SET_TLS != 0 && tls >= TOP {
            return error(EAGAIN);
        }
        let mut regs = self.regs()?.clone();
        regs.rax = 0;
        if stack != 0 {
            regs.rsp = stack;
        }
        if flags & SET_TLS != 0 {
            regs.fs = tls;
        }
        let (tid, pid) = if flags & THREAD != 0 {
            (self.w.fresh_id(), self.pid)
        } else {
            let pid = self.w.duplicate(self.h, self.pid).ok_or(Stop::Error(EAGAIN))?;
            (pid, pid)
        };
        if flags & PARENT_SET != 0 {
            self.mem()?.put_u32(parent_tid, tid)?;
        }
        if flags & CHILD_SET != 0 {
            if let Some(p) = self.w.procs.get_mut(&pid) {
                p.mem.put_u32(child_tid, tid)?;
            }
        }
        let signals = self.w.tasks.get(&self.tid).ok_or(Stop::Kept)?.signals;
        self.w.add_task(tid, pid, regs, win::Thread::default());
        if let Some(task) = self.w.tasks.get_mut(&tid) {
            task.signals = signal::Mask { pending: 0, ..signals };
            if flags & THREAD != 0 {
                task.signals.stack = (0, 0);
            }
            if flags & CHILD_CLEAR != 0 {
                task.clear_tid = child_tid;
            }
        }
        Ok(tid.into())
    }

    fn strings(&mut self, mut list: u64) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut total = 0;
        while list != 0 {
            let at = self.mem()?.u64(list)?;
            if at == 0 {
                break;
            }
            let text = self.string(at)?;
            total += text.len() + 9;
            if total > 1 << 20 {
                return error(E2BIG);
            }
            out.push(text);
            list += 8;
        }
        Ok(out)
    }

    fn exec(&mut self, path: u64, args: u64, env: u64) -> Result<u64> {
        let given = self.string(path)?;
        let mut path = self.path(path)?;
        let (mut args, env) = (self.strings(args)?, self.strings(env)?);
        if self.w.stat(self.h, self.pid, &path)?.folder {
            return error(EACCES);
        }
        let mut start = [0; 128];
        let n = self.h.read(&path, 0, &mut start).ok_or(Stop::Error(EACCES))?;
        // A script names the program that runs it.
        if let Some(line) = start[..n].strip_prefix(b"#!") {
            let line = line.split(|&b| b == b'\n').next().unwrap_or(&[]);
            let line = String::from_utf8_lossy(line).into_owned();
            let mut words = line.trim().splitn(2, ' ');
            let program = words.next().unwrap_or("");
            let mut all: Vec<String> = [program.into()].into();
            all.extend(words.next().map(|w| w.trim().into()));
            all.push(given);
            all.extend(args.into_iter().skip(1));
            (path, args) = (self.w.path(self.pid, program), all);
            self.w.stat(self.h, self.pid, &path)?;
        } else if !start.starts_with(b"\x7FELF") {
            return error(ENOEXEC);
        }
        let session = self.p()?.session;
        match self.w.replace(self.h, self.tid, &Program { path: &path, args: &args, env: &env }) {
            Ok(()) => Err(Stop::Kept),
            Err(reason) => {
                self.w.report(session, &format!("{path}：{reason}"));
                error(ENOEXEC)
            }
        }
    }

    fn wait(&mut self, which: i32, status: u64, options: u64) -> Result<u64> {
        let (me, group) = (self.pid, self.p()?.group);
        let mine = |(&pid, p): &(&Pid, &Process<S>)| {
            p.parent == me && match which {
                1.. => pid == which as u32,
                0 => p.group == group,
                -1 => true,
                _ => p.group == which.unsigned_abs(),
            }
        };
        let mut children = self.w.procs.iter().filter(mine).peekable();
        if children.peek().is_none() {
            return error(ECHILD);
        }
        match children.find_map(|(&pid, p)| Some((pid, p.status?))) {
            Some((pid, code)) => {
                if status != 0 {
                    self.mem()?.put_u32(status, code as u32 & 0xFFFF)?;
                }
                self.w.procs.remove(&pid);
                Ok(pid.into())
            }
            None if options & 1 != 0 => Ok(0),
            None => Err(Stop::Wait(None)),
        }
    }

    fn futex(&mut self, a: [u64; 6]) -> Result<u64> {
        let [at, op, value, timeout, ..] = a;
        match op & 0x7F {
            // WAIT, WAIT_BITSET
            wait @ (0 | 9) => {
                let waiting = self.w.is_waiting(self.tid);
                let task = self.w.tasks.get(&self.tid).ok_or(Stop::Kept)?;
                if waiting && task.futex == 0 {
                    return Ok(0); // woken
                }
                if !waiting && self.mem()?.u32(at)? != value as u32 {
                    return error(EAGAIN);
                }
                let timeout = match self.time_arg(timeout)? {
                    Some(t) if wait == 9 => Some(t.saturating_sub(self.time(if op & 0x100 != 0 { 0 } else { 1 }))),
                    t => t,
                };
                self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.futex = at;
                self.wait_for(timeout)?;
                self.w.tasks.get_mut(&self.tid).ok_or(Stop::Kept)?.futex = 0;
                error(ETIMEDOUT)
            }
            1 | 10 => Ok(self.w.wake(self.pid, at, value as u32 as usize)),
            // REQUEUE, CMP_REQUEUE: waking everyone is allowed, only slower
            3 | 4 => {
                if op & 0x7F == 4 && self.mem()?.u32(at)? != a[5] as u32 {
                    return error(EAGAIN);
                }
                Ok(self.w.wake(self.pid, at, usize::MAX))
            }
            // WAKE_OP
            5 => {
                let (other, code) = (a[4], a[5] as u32);
                let old = self.mem()?.u32(other)?;
                let sign = |v: u32| ((v << 20) as i32 >> 20) as u32;
                let (arg, against) = (sign(code >> 12 & 0xFFF), sign(code & 0xFFF));
                let new = match code >> 28 & 7 {
                    0 => arg,
                    1 => old.wrapping_add(arg),
                    2 => old | arg,
                    3 => old & !arg,
                    _ => old ^ arg,
                };
                self.mem()?.put_u32(other, new)?;
                let (o, g) = (old as i32, against as i32);
                let second = match code >> 24 & 15 {
                    0 => o == g,
                    1 => o != g,
                    2 => o < g,
                    3 => o <= g,
                    4 => o > g,
                    _ => o >= g,
                };
                let first = self.w.wake(self.pid, at, value as u32 as usize);
                Ok(first + if second { self.w.wake(self.pid, other, timeout as u32 as usize) } else { 0 })
            }
            _ => error(ENOSYS),
        }
    }
}

fn access_of(protection: u64) -> u8 {
    [(1, READ), (2, WRITE), (4, EXEC)].iter().filter(|(bit, _)| protection & bit != 0).fold(0, |a, (_, b)| a | b)
}

fn mode_of(stat: Stat, kind: u32) -> u32 {
    match (kind, stat.folder) {
        (0, true) => 0o040755,
        (0, false) => 0o100755,
        (kind, _) => kind | 0o666,
    }
}

