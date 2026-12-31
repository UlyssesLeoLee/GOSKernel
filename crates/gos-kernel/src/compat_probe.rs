//! Boot-time self-test of the sandbox: page tables, ring 3, system calls.

use alloc::string::String;
use alloc::vec::Vec;

use gos_compat::{sample, FileError, Host, Stat};
use k_compat::{cpu, time, PageSpace, World};

/// Two files and nothing else.
struct Files {
    linux: Vec<u8>,
    windows: Vec<u8>,
}

impl Files {
    fn data(&self, path: &str) -> Option<&[u8]> {
        match path {
            "/linux" => Some(&self.linux),
            "/windows.exe" => Some(&self.windows),
            _ => None,
        }
    }
}

impl Host for Files {
    type Space = PageSpace;
    fn space(&mut self) -> Option<PageSpace> {
        PageSpace::new()
    }
    fn now(&self) -> u64 {
        time::now()
    }
    fn clock(&self) -> u64 {
        0
    }
    fn random(&mut self) -> u64 {
        time::random()
    }
    fn stat(&mut self, path: &str) -> Option<Stat> {
        self.data(path).map(|d| Stat { size: d.len() as u64, ..Stat::default() })
    }
    fn list(&mut self, _: &str) -> Option<Vec<(String, Stat)>> {
        None
    }
    fn read(&mut self, path: &str, at: u64, out: &mut [u8]) -> Option<usize> {
        let rest = self.data(path)?.get(at as usize..).unwrap_or(&[]);
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        Some(n)
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn create_folder(&mut self, _: &str) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn remove(&mut self, _: &str) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
}

pub fn run() -> Result<(), &'static str> {
    cpu::init();
    let free = k_compat::space::available();
    let mut files = Files { linux: sample::linux(), windows: sample::windows() };
    for (path, text) in [("/linux", sample::LINUX_TEXT), ("/windows.exe", sample::WINDOWS_TEXT)] {
        let mut world = World::new(256);
        let session = world.launch(&mut files, path, &[]).map_err(|_| "FAIL (not loaded)")?;
        // Each needs a handful of system calls and page faults.
        for _ in 0..1000 {
            let Some(tid) = world.next(&mut files) else { break };
            let Some((regs, space)) = world.context(tid) else { break };
            let trap = cpu::run(regs, space);
            world.trap(&mut files, tid, trap);
        }
        let session = &world.sessions[&session];
        if session.ended != Some(0) {
            return Err("FAIL (did not end)");
        }
        if !session.terminal.screen.text().starts_with(text.trim_end()) {
            return Err("FAIL (wrong text)");
        }
    }
    if k_compat::space::available() != free { Err("FAIL (memory lost)") } else { Ok(()) }
}
