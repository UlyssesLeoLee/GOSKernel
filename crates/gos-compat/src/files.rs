//! Files, folders, pipes and the other things a program holds open.

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;

use spin::Mutex;

use crate::mem::Space;
use crate::world::{Pid, World};

/// Largest file a program may produce.
const MAX_SIZE: usize = 1 << 20;
/// Most file content held in memory for all programs together.
const MAX_OPEN: usize = 8 << 20;
const PIPE_SIZE: usize = 16 * 1024;
pub const MAX_FDS: i32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    NotFound,
    Exists,
    Denied,
    IsFolder,
    NotFolder,
    NotEmpty,
    TooLarge,
    NoSpace,
    BadName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Stat {
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub time: u64,
    pub id: u64,
}

/// What the kernel provides.  Paths are absolute, normalised, with `/`.
pub trait Host {
    type Space: Space;
    /// An empty address space, or `None` when memory has run out.
    fn space(&mut self) -> Option<Self::Space>;
    /// Nanoseconds since the start.
    fn now(&self) -> u64;
    /// Nanoseconds since 1970.
    fn clock(&self) -> u64;
    fn random(&mut self) -> u64;

    fn stat(&mut self, path: &str) -> Option<Stat>;
    fn list(&mut self, path: &str) -> Option<Vec<(String, Stat)>>;
    /// Bytes read; fewer than asked for only at the end of the file.
    fn read(&mut self, path: &str, at: u64, out: &mut [u8]) -> Option<usize>;
    /// Create the file or replace its content.
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FileError>;
    fn create_folder(&mut self, path: &str) -> Result<(), FileError>;
    fn remove(&mut self, path: &str) -> Result<(), FileError>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError>;
}

pub fn read_all<H: Host>(host: &mut H, path: &str, max: usize) -> Option<Vec<u8>> {
    let stat = host.stat(path).filter(|s| !s.folder && s.size <= max as u64)?;
    let mut data = vec![0; stat.size as usize];
    let n = host.read(path, 0, &mut data)?;
    data.truncate(n);
    Some(data)
}

/// Content shared by everyone who has the same file open.
pub struct Inode {
    pub path: String,
    /// Loaded once someone writes.
    data: Option<Vec<u8>>,
    size: u64,
    dirty: bool,
    removed: bool,
}

pub struct OpenFile {
    pub inode: Arc<Mutex<Inode>>,
    pub at: u64,
    pub append: bool,
    pub readable: bool,
    pub writable: bool,
}

pub struct OpenFolder {
    pub path: String,
    pub entries: Vec<(String, Stat)>,
    pub next: usize,
}

/// Each end holds a marker, and watches the other end's.
#[derive(Clone)]
pub struct PipeEnd {
    data: Arc<Mutex<VecDeque<u8>>>,
    _here: Arc<()>,
    other: Weak<()>,
}

impl PipeEnd {
    fn closed(&self) -> bool {
        self.other.strong_count() == 0
    }

    pub fn len(&self) -> usize {
        self.data.lock().len()
    }
}

pub fn pipe() -> (PipeEnd, PipeEnd) {
    let data = Arc::new(Mutex::new(VecDeque::new()));
    let (reader, writer) = (Arc::new(()), Arc::new(()));
    let (to_reader, to_writer) = (Arc::downgrade(&reader), Arc::downgrade(&writer));
    (
        PipeEnd { data: data.clone(), _here: reader, other: to_writer },
        PipeEnd { data, _here: writer, other: to_reader },
    )
}

/// Something to wait for on Windows, or an `eventfd`.
#[derive(Debug, Default)]
pub struct Event {
    pub count: u64,
    /// Stays set until reset.
    pub manual: bool,
    pub max: u64,
}

#[derive(Debug, Default)]
pub struct Owner {
    pub task: u32,
    pub depth: u32,
}

#[derive(Clone)]
pub enum Object {
    Terminal,
    Null,
    Zero,
    Random,
    File(Arc<Mutex<OpenFile>>),
    Folder(Arc<Mutex<OpenFolder>>),
    Reader(PipeEnd),
    Writer(PipeEnd),
    Event(Arc<Mutex<Event>>),
    Mutex(Arc<Mutex<Owner>>),
    /// A Windows thread; the exit code once it has ended.
    Thread(u32, Arc<Mutex<Option<u32>>>),
    Process(Pid),
    /// A waitable timer: goes off at `max`.
    Timer(Arc<Mutex<Event>>),
    /// A completion port: key, overlapped, bytes.
    Port(Arc<Mutex<VecDeque<[u64; 3]>>>),
    /// Watched descriptors: number, events, data.
    Poll(Arc<Mutex<Vec<(i32, u32, u64)>>>),
}

#[derive(Clone)]
pub struct Fd {
    pub object: Object,
    pub close_on_exec: bool,
    pub nonblock: bool,
}

impl Fd {
    pub fn new(object: Object) -> Self {
        Fd { object, close_on_exec: false, nonblock: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoError {
    /// Nothing there yet.
    Wait,
    /// The reading end of the pipe is gone.
    Broken,
    /// Not something to read from or write to.
    Unsuited,
    File(FileError),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OpenMode {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub create: bool,
    pub exclusive: bool,
    pub truncate: bool,
}

/// Join and normalise; `..` stops at the root.
pub fn normalise(base: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let base = if path.starts_with('/') { "" } else { base };
    for part in base.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            _ => parts.push(part),
        }
    }
    let mut out = String::new();
    for part in &parts {
        out.push('/');
        out.push_str(part);
    }
    if out.is_empty() { "/".to_string() } else { out }
}

pub fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &path[..i],
    }
}

pub fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

impl<S: Space> World<S> {
    /// Give an object the lowest free number from `from` on.
    pub(crate) fn install(&mut self, pid: Pid, fd: Fd, from: i32) -> Option<i32> {
        let fds = &mut self.procs.get_mut(&pid)?.fds;
        let n = (from.max(0)..MAX_FDS).find(|n| !fds.contains_key(n))?;
        fds.insert(n, fd);
        Some(n)
    }

    /// Absolute path for `path` as the program `pid` means it.  `/tmp` is a
    /// folder in its home.
    pub(crate) fn path(&self, pid: Pid, path: &str) -> String {
        let Some(p) = self.procs.get(&pid) else { return "/".into() };
        let path = normalise(&p.cwd, path);
        match path.strip_prefix("/tmp") {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => p.home.clone() + "/tmp" + rest,
            _ if path == "/proc/self/exe" => p.exe.clone(),
            _ => path,
        }
    }

    fn may_write(&self, pid: Pid, path: &str) -> bool {
        self.procs.get(&pid).is_some_and(|p| {
            self.files_allowed(p.session) && path.strip_prefix(p.home.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }

    pub(crate) fn stat<H: Host>(&mut self, h: &mut H, pid: Pid, path: &str) -> Result<Stat, FileError> {
        if let Some(rest) = path.strip_prefix("/dev/") {
            return device(rest).map(|_| Stat { id: 5, ..Stat::default() }).ok_or(FileError::NotFound);
        }
        let Some(p) = self.procs.get(&pid) else { return Err(FileError::NotFound) };
        if !self.files_allowed(p.session) {
            return Err(FileError::Denied);
        }
        if let Some(inode) = self.inodes.get(path).and_then(Weak::upgrade) {
            let (inode, stat) = (inode.lock(), h.stat(path));
            if !inode.removed {
                return Ok(Stat { size: inode.size, ..stat.unwrap_or_default() });
            }
        }
        let implied = || {
            let own = path == p.home || path == "/dev" || p.home.strip_prefix(path).is_some_and(|r| r.starts_with('/'));
            (own || path == p.home.clone() + "/tmp").then_some(Stat { folder: true, id: 3, ..Stat::default() })
        };
        h.stat(path).or_else(implied).ok_or(FileError::NotFound)
    }

    pub(crate) fn open<H: Host>(&mut self, h: &mut H, pid: Pid, path: &str, mode: OpenMode) -> Result<Object, FileError> {
        if let Some(object) = path.strip_prefix("/dev/").and_then(device) {
            return Ok(object);
        }
        let stat = match self.stat(h, pid, path) {
            Ok(_) if mode.create && mode.exclusive => return Err(FileError::Exists),
            Ok(stat) => Some(stat),
            Err(FileError::NotFound) if mode.create => None,
            Err(e) => return Err(e),
        };
        if stat.is_some_and(|s| s.folder) {
            if mode.write {
                return Err(FileError::IsFolder);
            }
            let entries = h.list(path).unwrap_or_default();
            return Ok(Object::Folder(Arc::new(Mutex::new(OpenFolder { path: path.into(), entries, next: 0 }))));
        }
        if (mode.write || stat.is_none()) && !self.may_write(pid, path) {
            return Err(FileError::Denied);
        }
        if stat.is_none() {
            self.make_folders(h, pid, parent(path))?;
        }
        let inode = match self.inodes.get(path).and_then(Weak::upgrade).filter(|i| !i.lock().removed) {
            Some(inode) => inode,
            None => {
                let new = stat.is_none();
                let size = stat.map_or(0, |s| s.size);
                let inode = Inode { path: path.into(), data: new.then(Vec::new), size, dirty: new, removed: false };
                let inode = Arc::new(Mutex::new(inode));
                self.inodes.retain(|_, i| i.strong_count() > 0);
                self.inodes.insert(path.into(), Arc::downgrade(&inode));
                inode
            }
        };
        if mode.truncate && mode.write {
            let mut inode = inode.lock();
            inode.dirty |= inode.size > 0;
            (inode.data, inode.size) = (Some(Vec::new()), 0);
        }
        // A new file is there for others right away.
        flush(h, &inode)?;
        let file = OpenFile { inode, at: 0, append: mode.append, readable: mode.read, writable: mode.write };
        Ok(Object::File(Arc::new(Mutex::new(file))))
    }

    /// The home folder comes into being with the first file in it.
    fn make_folders<H: Host>(&mut self, h: &mut H, pid: Pid, path: &str) -> Result<(), FileError> {
        match h.stat(path) {
            Some(s) if s.folder => return Ok(()),
            Some(_) => return Err(FileError::NotFolder),
            None => {}
        }
        // Only folders that the program is told exist are made for it.
        if !self.stat(h, pid, path)?.folder {
            return Err(FileError::NotFolder);
        }
        self.make_folders(h, pid, parent(path))?;
        h.create_folder(path)
    }

    pub(crate) fn create_folder<H: Host>(&mut self, h: &mut H, pid: Pid, path: &str) -> Result<(), FileError> {
        if self.stat(h, pid, path).is_ok() {
            return Err(FileError::Exists);
        }
        if !self.may_write(pid, path) {
            return Err(FileError::Denied);
        }
        self.make_folders(h, pid, parent(path))?;
        h.create_folder(path)
    }

    /// `folder`: whether the caller asked to remove a folder.
    pub(crate) fn remove<H: Host>(&mut self, h: &mut H, pid: Pid, path: &str, folder: bool) -> Result<(), FileError> {
        let stat = self.stat(h, pid, path)?;
        if !self.may_write(pid, path) {
            return Err(FileError::Denied);
        }
        match (folder, stat.folder) {
            (true, false) => return Err(FileError::NotFolder),
            (false, true) => return Err(FileError::IsFolder),
            (true, true) if h.list(path).is_some_and(|l| !l.is_empty()) => return Err(FileError::NotEmpty),
            _ => {}
        }
        // Whoever still has it open keeps the content.
        if let Some(inode) = self.inodes.remove(path).and_then(|i| i.upgrade()) {
            load(h, &mut inode.lock())?;
            inode.lock().removed = true;
        }
        h.remove(path)
    }

    pub(crate) fn rename<H: Host>(&mut self, h: &mut H, pid: Pid, from: &str, to: &str) -> Result<(), FileError> {
        let stat = self.stat(h, pid, from)?;
        if !self.may_write(pid, from) || !self.may_write(pid, to) {
            return Err(FileError::Denied);
        }
        if from == to {
            return Ok(());
        }
        self.make_folders(h, pid, parent(to))?;
        if let Some(inode) = self.inodes.get(from).and_then(Weak::upgrade) {
            flush(h, &inode)?;
        }
        if self.stat(h, pid, to).is_ok() {
            self.remove(h, pid, to, stat.folder)?;
        }
        h.rename(from, to)?;
        if let Some(inode) = self.inodes.remove(from) {
            if let Some(inode) = inode.upgrade() {
                inode.lock().path = to.into();
            }
            self.inodes.insert(to.into(), inode);
        }
        Ok(())
    }

    /// Let go of an object, saving a file with its last holder.
    pub(crate) fn release<H: Host>(&mut self, h: &mut H, object: Object) -> Result<(), FileError> {
        self.events += 1;
        match object {
            Object::File(file) if Arc::strong_count(&file) == 1 => {
                let inode = file.lock().inode.clone();
                flush(h, &inode)
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn read_from<H: Host>(&mut self, h: &mut H, pid: Pid, object: &Object, max: usize, at: Option<u64>) -> Result<Vec<u8>, IoError> {
        let max = max.min(1 << 20);
        match object {
            Object::Terminal => self.terminal(pid).and_then(|t| t.read(max)).ok_or(IoError::Wait),
            Object::Null => Ok(Vec::new()),
            Object::Zero => Ok(vec![0; max]),
            Object::Random => Ok((0..max).map(|_| h.random() as u8).collect()),
            Object::File(file) => {
                let mut file = file.lock();
                if !file.readable {
                    return Err(IoError::Unsuited);
                }
                let from = at.unwrap_or(file.at);
                let data = read_inode(h, &file.inode.lock(), from, max).ok_or(IoError::File(FileError::NotFound))?;
                if at.is_none() {
                    file.at += data.len() as u64;
                }
                Ok(data)
            }
            Object::Folder(_) => Err(IoError::File(FileError::IsFolder)),
            Object::Reader(pipe) => {
                let mut data = pipe.data.lock();
                if data.is_empty() && max > 0 && !pipe.closed() {
                    return Err(IoError::Wait);
                }
                self.events += 1;
                let n = data.len().min(max);
                Ok(data.drain(..n).collect())
            }
            _ => Err(IoError::Unsuited),
        }
    }

    pub(crate) fn write_to<H: Host>(&mut self, h: &mut H, pid: Pid, object: &Object, bytes: &[u8], at: Option<u64>) -> Result<usize, IoError> {
        match object {
            Object::Terminal => {
                self.terminal(pid).ok_or(IoError::Unsuited)?.write(bytes);
                Ok(bytes.len())
            }
            Object::Null | Object::Zero | Object::Random => Ok(bytes.len()),
            Object::File(file) => {
                let held: usize = self.inodes.values().filter_map(Weak::upgrade).map(|i| i.lock().data.as_ref().map_or(0, Vec::len)).sum();
                if held + bytes.len() > MAX_OPEN {
                    return Err(IoError::File(FileError::NoSpace));
                }
                let mut file = file.lock();
                if !file.writable {
                    return Err(IoError::Unsuited);
                }
                let mut inode = file.inode.lock();
                let at_end = file.append && at.is_none();
                let from = if at_end { inode.size } else { at.unwrap_or(file.at) };
                write_inode(h, &mut inode, from, bytes).map_err(IoError::File)?;
                drop(inode);
                if at.is_none() {
                    file.at = from + bytes.len() as u64;
                }
                Ok(bytes.len())
            }
            Object::Writer(pipe) => {
                if pipe.closed() {
                    return Err(IoError::Broken);
                }
                let mut data = pipe.data.lock();
                let room = PIPE_SIZE - data.len();
                if room == 0 && !bytes.is_empty() {
                    return Err(IoError::Wait);
                }
                let n = room.min(bytes.len());
                data.extend(&bytes[..n]);
                self.events += 1;
                Ok(n)
            }
            _ => Err(IoError::Unsuited),
        }
    }

    /// Can it be read from and written to without waiting?  The third flag
    /// says that the other end is gone.
    pub(crate) fn ready(&mut self, pid: Pid, object: &Object) -> (bool, bool, bool) {
        match object {
            Object::Terminal => (self.terminal(pid).is_some_and(|t| t.readable()), true, false),
            Object::Reader(p) => (p.len() > 0, false, p.closed()),
            Object::Writer(p) => (false, p.len() < PIPE_SIZE, p.closed()),
            Object::Event(e) => (e.lock().count > 0, true, false),
            _ => (true, true, false),
        }
    }
}

pub fn size_of(file: &OpenFile) -> u64 {
    file.inode.lock().size
}

pub fn resize<H: Host>(h: &mut H, file: &OpenFile, size: u64) -> Result<(), FileError> {
    if !file.writable {
        return Err(FileError::Denied);
    }
    if size > MAX_SIZE as u64 {
        return Err(FileError::TooLarge);
    }
    let mut inode = file.inode.lock();
    load(h, &mut inode)?;
    if let Some(data) = &mut inode.data {
        data.resize(size as usize, 0);
    }
    (inode.size, inode.dirty) = (size, true);
    Ok(())
}

fn load<H: Host>(h: &mut H, inode: &mut Inode) -> Result<(), FileError> {
    if inode.data.is_none() {
        inode.data = Some(read_all(h, &inode.path, MAX_SIZE).ok_or(FileError::TooLarge)?);
    }
    Ok(())
}

pub fn flush<H: Host>(h: &mut H, inode: &Mutex<Inode>) -> Result<(), FileError> {
    let mut inode = inode.lock();
    if inode.dirty && !inode.removed {
        inode.dirty = false;
        if let Some(data) = &inode.data {
            return h.write(&inode.path, data);
        }
    }
    Ok(())
}

pub fn read_inode<H: Host>(h: &mut H, inode: &Inode, at: u64, max: usize) -> Option<Vec<u8>> {
    let from = at.min(inode.size);
    let len = (inode.size - from).min(max as u64) as usize;
    match &inode.data {
        Some(data) => Some(data[from as usize..from as usize + len].to_vec()),
        None => {
            let mut out = vec![0; len];
            let n = h.read(&inode.path, from, &mut out)?;
            out.truncate(n);
            Some(out)
        }
    }
}

fn write_inode<H: Host>(h: &mut H, inode: &mut Inode, at: u64, bytes: &[u8]) -> Result<(), FileError> {
    let end = usize::try_from(at).ok().and_then(|at| at.checked_add(bytes.len())).filter(|&e| e <= MAX_SIZE).ok_or(FileError::TooLarge)?;
    load(h, inode)?;
    if let Some(data) = &mut inode.data {
        if data.len() < end {
            data.resize(end, 0);
        }
        data[at as usize..end].copy_from_slice(bytes);
        inode.size = data.len() as u64;
    }
    inode.dirty = true;
    Ok(())
}

fn device(name: &str) -> Option<Object> {
    Some(match name {
        "null" => Object::Null,
        "zero" => Object::Zero,
        "random" | "urandom" => Object::Random,
        "tty" | "console" | "stdin" | "stdout" | "stderr" => Object::Terminal,
        _ => return None,
    })
}
