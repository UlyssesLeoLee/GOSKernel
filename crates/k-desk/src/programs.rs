//! Linux and Windows programs: what they see of this system, and how they start.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gos_compat::{FileError, Host, Kind, Stat, Trap};
use gos_desk::{App, Desk, Program};
use gos_files::{Error, NodeKey, NodeKind, Store, ROOT, TRASH};
use gos_protocol::keys::KeyPress;
use k_compat::share::Share;
use k_compat::{cpu, space, time, PageSpace, Programs, World};

use crate::{FILES_VEC, TICKS_PER_SECOND};

/// Where the launcher's folder appears.
const SHARED: &str = "/apps";
/// Longest time programs run before the kernel looks around, in nanoseconds.
/// Interrupts end it earlier.
const SLICE: u64 = 4_000_000;
/// Files that a search for programs looks at.
const MAX_LISTED: usize = 200;

/// The file graph, with the launcher's folder in it.
struct Disk<'a> {
    store: &'a mut Store,
    share: &'a mut Option<Share>,
    clock: u64,
}

fn error(e: Error) -> FileError {
    match e {
        Error::NotFound => FileError::NotFound,
        Error::NotAFolder => FileError::NotFolder,
        Error::NotAFile => FileError::IsFolder,
        Error::BadName => FileError::BadName,
        Error::NameTaken => FileError::Exists,
        Error::WouldLoop | Error::Fixed => FileError::Denied,
        Error::TooLarge => FileError::TooLarge,
        Error::Full => FileError::NoSpace,
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl Disk<'_> {
    fn find(&self, path: &str) -> Option<NodeKey> {
        self.store.resolve(path).filter(|&k| !self.store.is_inside(k, TRASH))
    }

    fn describe(&self, key: NodeKey) -> Option<Stat> {
        let folder = match self.store.kind(key)? {
            NodeKind::Folder => true,
            NodeKind::File => false,
            _ => return None,
        };
        let time = self.store.versions(key).first().map_or(0, |v| v.time);
        let size = self.store.read(key).map_or(0, <[u8]>::len) as u64;
        // Below 16 are the numbers of the sandbox's own files.
        Some(Stat { folder, size, time, id: u64::from(key.0) + 16 })
    }

    fn parent(&self, path: &str) -> Result<(NodeKey, String), FileError> {
        let (folder, name) = split(path);
        let folder = if folder.is_empty() { Some(ROOT) } else { self.find(folder) };
        Ok((folder.ok_or(FileError::NotFound)?, name.into()))
    }

    /// The path inside the launcher's folder.  Its `lib` and `lib64` also stand
    /// where dynamically linked programs look for their libraries.
    fn shared<'p>(&mut self, path: &'p str) -> Option<(&mut Share, &'p str)> {
        let share = self.share.as_mut()?;
        let inside = match path.strip_prefix(SHARED) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.trim_start_matches('/'),
            _ if path.starts_with("/lib/") || path.starts_with("/lib64/") || path.starts_with("/usr/lib/") => &path[1..],
            _ => return None,
        };
        Some((share, inside))
    }
}

impl Host for Disk<'_> {
    type Space = PageSpace;

    fn space(&mut self) -> Option<PageSpace> {
        PageSpace::new()
    }
    fn now(&self) -> u64 {
        time::now()
    }
    fn clock(&self) -> u64 {
        self.clock * 1_000_000_000 + time::now() % 1_000_000_000
    }
    fn random(&mut self) -> u64 {
        time::random()
    }

    fn stat(&mut self, path: &str) -> Option<Stat> {
        if let Some(found) = self.shared(path).and_then(|(share, inside)| share.stat(inside)) {
            return Some(found);
        }
        self.find(path).and_then(|k| self.describe(k))
    }

    fn list(&mut self, path: &str) -> Option<Vec<(String, Stat)>> {
        if let Some(found) = self.shared(path).and_then(|(share, inside)| share.list(inside)) {
            return Some(found);
        }
        let folder = self.find(path).filter(|&k| self.store.kind(k) == Some(NodeKind::Folder))?;
        let children = self.store.children(folder).into_iter().filter(|&k| k != TRASH);
        let mut list: Vec<_> =
            children.filter_map(|k| Some((self.store.name(k).to_string(), self.describe(k)?))).collect();
        if path == "/" {
            if let Some(apps) = self.stat(SHARED).filter(|_| self.share.is_some()) {
                list.retain(|e| e.0 != SHARED[1..]);
                list.push((SHARED[1..].into(), apps));
            }
        }
        Some(list)
    }

    fn read(&mut self, path: &str, at: u64, out: &mut [u8]) -> Option<usize> {
        if let Some(found) = self.shared(path).and_then(|(share, inside)| share.read(inside, at, out)) {
            return Some(found);
        }
        let data = self.find(path).and_then(|k| self.store.read(k))?;
        let rest = data.get(usize::try_from(at).ok()?..).unwrap_or(&[]);
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        Some(n)
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FileError> {
        match self.find(path) {
            Some(file) => self.store.write(file, data, "程序", self.clock).map(drop).map_err(error),
            None => {
                let (folder, name) = self.parent(path)?;
                self.store.create_file(folder, &name, data, self.clock).map(drop).map_err(error)
            }
        }
    }

    fn create_folder(&mut self, path: &str) -> Result<(), FileError> {
        let (folder, name) = self.parent(path)?;
        self.store.create_folder(folder, &name, self.clock).map(drop).map_err(error)
    }

    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        let key = self.find(path).ok_or(FileError::NotFound)?;
        // Not into the trash: programs make and remove many files.
        self.store.delete(key).and_then(|()| self.store.delete(key)).map_err(error)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        let key = self.find(from).ok_or(FileError::NotFound)?;
        let (folder, name) = self.parent(to)?;
        if self.store.is_inside(folder, key) {
            return Err(FileError::Denied);
        }
        if let Some(old) = self.find(to).filter(|&old| old != key) {
            self.store.delete(old).and_then(|()| self.store.delete(old)).map_err(error)?;
        }
        self.store.move_to(key, folder).and_then(|()| self.store.rename(key, &name)).map_err(error)
    }
}

/// A program that waits for its system's node to agree.
struct Waiting {
    path: String,
    args: Vec<String>,
    kind: Kind,
    granted: u32,
    since: u64,
    /// Copy its output to the serial port.
    mirror: bool,
}

pub(crate) struct Sandbox {
    world: World,
    nodes: Programs,
    share: Option<Share>,
    waiting: Option<Waiting>,
    /// Grants that have been used or seen.
    granted: [u32; 2],
    /// The program whose output is copied.
    mirrored: Option<u32>,
    output: Vec<u8>,
    /// Seconds since 1970.
    clock: u64,
}

const KINDS: [Kind; 2] = [Kind::Linux, Kind::Windows];

impl Sandbox {
    /// Also returns the command line the launcher wants to have run.
    pub fn new() -> (Self, Option<String>) {
        let mut share = Share::open();
        let first = share.as_mut().and_then(Share::command_line);
        // The kernel, the disk and other programs need some of the memory.
        let sandbox = Sandbox {
            world: World::new(space::available() / 4 * 3),
            nodes: Programs::default(),
            share,
            waiting: None,
            granted: KINDS.map(k_compat::granted),
            mirrored: None,
            output: Vec::new(),
            clock: 0,
        };
        (sandbox, first)
    }

    fn split<'a>(&'a mut self, store: &'a mut Store) -> (&'a mut World, Disk<'a>) {
        (&mut self.world, Disk { store, share: &mut self.share, clock: self.clock })
    }

    pub fn set_clock(&mut self, seconds: u64) {
        self.clock = seconds;
    }

    pub fn has_share(&self) -> bool {
        self.share.is_some()
    }

    /// Queue a program.  Its system's node has to agree first.
    pub fn start(&mut self, desk: &mut Desk, line: &[String], ticks: u64, mirror: bool) {
        let Some((name, args)) = line.split_first() else { return };
        if self.waiting.is_some() {
            return desk.say("上一个程序还在启动");
        }
        let (_, mut disk) = self.split(&mut desk.store);
        let mut tried = Vec::new();
        for folder in ["", "/", "/apps/"].into_iter().skip(usize::from(!name.starts_with('/'))) {
            tried.extend(["", ".exe"].map(|ending| alloc::format!("{folder}{name}{ending}")));
        }
        // A program in a folder of its own, like `tool/tool.exe`.
        tried.extend(["", ".exe"].map(|ending| alloc::format!("/apps/{name}/{name}{ending}")));
        let Some(path) = tried.into_iter().find(|p| disk.stat(p).is_some_and(|s| !s.folder)) else {
            return desk.say(alloc::format!("找不到程序 {name}"));
        };
        let mut start = [0; 4];
        let kind = disk.read(&path, 0, &mut start).and_then(|n| Kind::of(&start[..n]));
        let Some(kind) = kind else { return desk.say(alloc::format!("{path} 不是 Linux 或 Windows 程序")) };
        let granted = k_compat::granted(kind);
        if !k_compat::ask(kind) {
            return desk.say("兼容节点没有就绪");
        }
        self.waiting = Some(Waiting { path, args: args.to_vec(), kind, granted, since: ticks, mirror });
    }

    /// Everything that needs the runtime's lock.  Returns true if a program
    /// waits for its node.
    pub fn service(&mut self, desk: &mut Desk, ticks: u64) -> bool {
        let mut disk = Disk { store: &mut desk.store, share: &mut self.share, clock: self.clock };
        self.nodes.stop(|pid, ask| self.world.end(&mut disk, pid, ask));
        if let Some(w) = self.waiting.take() {
            if k_compat::granted(w.kind) != w.granted {
                self.launch(desk, w);
            } else if ticks.saturating_sub(w.since) > TICKS_PER_SECOND {
                desk.say("兼容节点没有同意启动程序");
            } else {
                self.waiting = Some(w);
            }
        }
        let granted = KINDS.map(k_compat::granted);
        if self.waiting.is_none() && granted != self.granted {
            self.granted = granted;
            // Someone else spoke to a node without naming a program.
            desk.show_apps();
        }
        self.nodes.follow(&mut self.world, FILES_VEC);
        self.waiting.is_some()
    }

    fn launch(&mut self, desk: &mut Desk, w: Waiting) {
        self.granted = KINDS.map(k_compat::granted);
        let (world, mut disk) = self.split(&mut desk.store);
        match world.launch(&mut disk, &w.path, &w.args) {
            Ok(session) => {
                let Some(s) = world.sessions.get_mut(&session) else { return };
                let name = s.name.clone();
                if w.mirror {
                    s.terminal.mirror = Some(Vec::new());
                    self.mirrored = Some(session);
                }
                desk.show_app(session, &name);
            }
            Err(why) => {
                if w.mirror {
                    self.output.extend(alloc::format!("{}: {why}\n", w.path).bytes());
                }
                desk.say(why);
            }
        }
    }

    /// Run programs until an interrupt or for a short while.  Returns false if
    /// none has anything to do.
    pub fn run(&mut self, store: &mut Store) -> bool {
        let start = time::now();
        let (world, mut disk) = self.split(store);
        loop {
            let Some(tid) = world.next(&mut disk) else { return false };
            let Some((regs, space)) = world.context(tid) else { return false };
            let trap = cpu::run(regs, space);
            let interrupted = trap == Trap::Interrupt;
            world.trap(&mut disk, tid, trap);
            if interrupted || gos_runtime::irq_pending() || time::now() - start > SLICE {
                return true;
            }
        }
    }

    pub fn press(&mut self, store: &mut Store, session: u32, press: KeyPress) {
        let (world, mut disk) = self.split(store);
        world.press(&mut disk, session, press);
    }

    pub fn paste(&mut self, session: u32, text: &str) {
        self.world.paste(session, text);
    }

    pub fn close(&mut self, store: &mut Store, session: u32) {
        let (world, mut disk) = self.split(store);
        world.close(&mut disk, session);
    }

    pub fn scroll(&mut self, session: u32, lines: i32) {
        if let Some(s) = self.world.sessions.get_mut(&session) {
            s.terminal.screen.scroll(lines);
        }
    }

    /// What can be seen of a terminal.
    pub fn text(&self, session: u32) -> Option<String> {
        let screen = &self.world.sessions.get(&session)?.terminal.screen;
        let line = |row| screen.line(row).iter().map(|c| c.ch).filter(|&c| c != '\0').collect::<String>();
        let mut text = String::new();
        for row in 0..gos_compat::ROWS {
            text.push_str(line(row).trim_end());
            text.push('\n');
        }
        Some(text.trim_end().into())
    }

    pub fn windows(&self) -> Vec<App<'_>> {
        let sessions = self.world.sessions.iter();
        sessions.map(|(&session, s)| App { session, name: &s.name, ended: s.ended, screen: &s.terminal.screen }).collect()
    }

    /// Name of the program at a node.
    pub fn name_of(&self, vector: u64) -> Option<&str> {
        self.nodes.name(vector)
    }

    /// Output copied since the last call.
    pub fn take_output(&mut self) -> Vec<u8> {
        if let Some(session) = self.mirrored {
            match self.world.sessions.get_mut(&session) {
                Some(s) => {
                    self.output.extend(s.terminal.mirror.as_mut().map(core::mem::take).unwrap_or_default());
                    if let Some(code) = s.ended {
                        self.output.extend(alloc::format!("\n[exit {code}]\n").bytes());
                        self.mirrored = None;
                    }
                }
                None => self.mirrored = None,
            }
        }
        core::mem::take(&mut self.output)
    }

    /// Programs in the launcher's folder and one level below.
    pub fn find_programs(&mut self) -> Vec<Program> {
        let Some(share) = self.share.as_mut() else { return Vec::new() };
        let mut files = Vec::new();
        for (name, stat) in share.list("").unwrap_or_default() {
            if stat.folder {
                let inner = share.list(&name).unwrap_or_default().into_iter().filter(|e| !e.1.folder);
                files.extend(inner.map(|e| alloc::format!("{name}/{}", e.0)));
            } else {
                files.push(name);
            }
        }
        // Libraries start like programs do.
        files.retain(|f| !f.contains(".so") && !f.to_ascii_lowercase().ends_with(".dll"));
        files.truncate(MAX_LISTED);
        let mut start = [0; 4];
        let program = |f: String| {
            let kind = share.read(&f, 0, &mut start).and_then(|n| Kind::of(&start[..n]))?;
            Some(Program { path: alloc::format!("{SHARED}/{f}"), kind })
        };
        files.into_iter().filter_map(program).collect()
    }
}
