//! The folder of programs the guest may read.  It cannot write there, nor see
//! anything outside.
//!
//! The guest writes the address of a request to port 0x5C4 and a command to
//! 0x5C8, and reads the length of the answer there.  A request holds
//! an offset (8 bytes), the address of a page for the answer (8), the size
//! wanted (4), the length of the path (4) and, at 64, the path.  The kernel's
//! side is `k_compat::share`.

use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::memory::{Region, PAGE};

const MAGIC: u32 = u32::from_le_bytes(*b"GOSH");
const FAILED: u32 = u32::MAX;

const STAT: u32 = 1;
const READ: u32 = 2;
const LIST: u32 = 3;
const COMMAND_LINE: u32 = 4;

const PATH: usize = 64;

#[derive(Default)]
pub struct Share {
    root: Option<PathBuf>,
    command_line: String,
    ram: Option<Arc<Region>>,
    request: u32,
    answer: u32,
    /// The file read last, and the folder listed last.
    file: Option<(PathBuf, File)>,
    folder: Option<(PathBuf, Vec<Vec<u8>>)>,
}

fn stat(m: &Metadata) -> Vec<u8> {
    let time = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    [&m.len().to_le_bytes()[..], &time.to_le_bytes(), &[u8::from(m.is_dir())]].concat()
}

impl Share {
    /// `command_line` is what the guest should start first; empty for nothing.
    pub fn new(root: &Path, command_line: &str) -> Result<Self, String> {
        // Symbolic links are followed only as long as they stay below this.
        let root = root.canonicalize().map_err(|e| format!("cannot open the folder {}: {e}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("{} is not a folder", root.display()));
        }
        Ok(Share { root: Some(root), command_line: command_line.into(), ..Share::default() })
    }

    pub fn connect(&mut self, ram: Arc<Region>) {
        self.ram = Some(ram);
    }

    pub fn read(&self, port: u16) -> u32 {
        match port {
            _ if self.root.is_none() => u32::MAX,
            0x5C0 => MAGIC,
            0x5C8 => self.answer,
            _ => u32::MAX,
        }
    }

    pub fn write(&mut self, port: u16, val: u32) {
        match port {
            0x5C4 => self.request = val,
            0x5C8 => self.answer = self.serve(val).unwrap_or(FAILED),
            _ => {}
        }
    }

    fn serve(&mut self, command: u32) -> Option<u32> {
        let ram = self.ram.clone()?;
        let page_at = |address: u64| address.checked_add(PAGE).is_some_and(|end| end <= ram.len() as u64);
        let mut request = [0; PAGE as usize];
        if !page_at(self.request.into()) {
            return None;
        }
        ram.read(self.request.into(), &mut request);
        let word = |at: usize| u64::from_le_bytes(request[at..at + 8].try_into().unwrap());
        let half = |at: usize| u32::from_le_bytes(request[at..at + 4].try_into().unwrap()) as usize;
        let (offset, data) = (word(0), word(8));
        let wanted = half(16).min(PAGE as usize);
        let path = std::str::from_utf8(request.get(PATH..PATH.checked_add(half(20))?)?).ok()?;
        if !page_at(data) {
            return None;
        }
        let answer = match command {
            STAT => stat(&fs::metadata(self.resolve(path)?).ok()?),
            READ => self.read_file(path, offset, wanted)?,
            LIST => self.list(path, usize::try_from(offset).ok()?, wanted)?,
            COMMAND_LINE => std::mem::take(&mut self.command_line).into_bytes(),
            _ => return None,
        };
        let answer = &answer[..answer.len().min(wanted)];
        ram.write(data, answer);
        Some(answer.len() as u32)
    }

    /// The host's path, unless it leads out of the shared folder.
    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        if !Path::new(path).components().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        let full = root.join(path).canonicalize().ok()?;
        full.starts_with(root).then_some(full)
    }

    fn read_file(&mut self, path: &str, offset: u64, wanted: usize) -> Option<Vec<u8>> {
        // Checked anew at the start of a file, so that a replaced one is seen.
        if offset == 0 || self.file.as_ref().is_none_or(|f| f.0 != Path::new(path)) {
            let full = self.resolve(path).filter(|p| p.is_file())?;
            self.file = Some((path.into(), File::open(full).ok()?));
        }
        let (_, file) = self.file.as_mut()?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut data = Vec::new();
        file.take(wanted as u64).read_to_end(&mut data).ok()?;
        Some(data)
    }

    /// Entries from number `first` on, as many as fit.
    fn list(&mut self, path: &str, first: usize, room: usize) -> Option<Vec<u8>> {
        if first == 0 || self.folder.as_ref().is_none_or(|f| f.0 != Path::new(path)) {
            let mut entries = Vec::new();
            for entry in fs::read_dir(self.resolve(path)?).ok()?.flatten() {
                let Ok(name) = entry.file_name().into_string() else { continue };
                let inside = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                let Some(m) = self.resolve(&inside).and_then(|p| fs::metadata(p).ok()) else { continue };
                if let Ok(len) = u8::try_from(name.len()) {
                    entries.push((name.clone(), [&stat(&m), &[len][..], name.as_bytes()].concat()));
                }
            }
            entries.sort();
            self.folder = Some((path.into(), entries.into_iter().map(|e| e.1).collect()));
        }
        let mut out = Vec::new();
        for entry in self.folder.as_ref()?.1.iter().skip(first) {
            if out.len() + entry.len() > room {
                break;
            }
            out.extend_from_slice(entry);
        }
        Some(out)
    }
}

/// Copy a file or folder into the shared folder, as `from` is named there.
pub fn add(root: &Path, from: &Path) -> std::io::Result<()> {
    let name = from.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let to = root.join(name);
    // Already in there; copying a file onto itself would empty it.
    if from.canonicalize()?.starts_with(root.canonicalize()?) {
        return Ok(());
    }
    copy(from, &to)
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return fs::copy(from, to).map(drop);
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        // Links could lead anywhere, even in circles.
        if !entry.file_type()?.is_symlink() {
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Guest {
        share: Share,
        ram: Arc<Region>,
        dir: PathBuf,
    }

    impl Guest {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gos-share-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("apps/sub")).unwrap();
            fs::write(dir.join("secret"), "secret").unwrap();
            fs::write(dir.join("apps/a.exe"), vec![7; 5000]).unwrap();
            fs::write(dir.join("apps/sub/b"), "b").unwrap();
            let mut share = Share::new(&dir.join("apps"), "a.exe -x").unwrap();
            let ram = Arc::new(Region::new(0, 4 * PAGE as usize));
            share.connect(ram.clone());
            Guest { share, ram, dir }
        }

        fn call(&mut self, command: u32, path: &str, offset: u64, wanted: u32) -> Option<Vec<u8>> {
            self.ram.write(PAGE, &offset.to_le_bytes());
            self.ram.write(PAGE + 8, &(2 * PAGE).to_le_bytes());
            self.ram.write(PAGE + 16, &wanted.to_le_bytes());
            self.ram.write(PAGE + 20, &(path.len() as u32).to_le_bytes());
            self.ram.write(PAGE + PATH as u64, path.as_bytes());
            self.share.write(0x5C4, PAGE as u32);
            self.share.write(0x5C8, command);
            let n = self.share.read(0x5C8);
            (n != FAILED).then(|| {
                let mut data = vec![0; n as usize];
                self.ram.read(2 * PAGE, &mut data);
                data
            })
        }
    }

    impl Drop for Guest {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn serves_files_and_folders() {
        let mut g = Guest::new("files");
        assert_eq!(g.share.read(0x5C0), MAGIC);
        assert_eq!(g.call(STAT, "a.exe", 0, 4096).unwrap()[..8], 5000u64.to_le_bytes());
        assert_eq!(g.call(STAT, "", 0, 4096).unwrap()[16], 1);
        assert_eq!(g.call(READ, "a.exe", 0, 4096).unwrap(), [7; 4096]);
        assert_eq!(g.call(READ, "a.exe", 4096, 9999).unwrap().len(), 904);
        assert_eq!(g.call(READ, "a.exe", 9000, 10).unwrap(), []);
        let list = g.call(LIST, "", 0, 4096).unwrap();
        assert!(list.windows(5).any(|w| w == b"a.exe") && list.ends_with(b"sub"));
        // An answer too long for one page comes in parts.
        assert_eq!(g.call(LIST, "", 0, 30).unwrap().len(), 23);
        assert!(g.call(LIST, "", 1, 30).unwrap().ends_with(b"sub"));
        assert_eq!(g.call(LIST, "", 2, 4096).unwrap(), []);
        assert_eq!(g.call(COMMAND_LINE, "", 0, 4096).unwrap(), b"a.exe -x");
        assert_eq!(g.call(COMMAND_LINE, "", 0, 4096).unwrap(), [], "only once");
    }

    #[test]
    fn nothing_leads_outside() {
        let mut g = Guest::new("outside");
        #[cfg(unix)]
        std::os::unix::fs::symlink(g.dir.join("secret"), g.dir.join("apps/link")).unwrap();
        let whole = g.dir.join("secret").to_str().unwrap().to_string();
        for path in ["../secret", "sub/../../secret", "/etc/passwd", "link", &whole, "C:\\secret", "none"] {
            assert_eq!(g.call(READ, path, 0, 10), None, "{path}");
            assert_eq!(g.call(STAT, path, 0, 100), None, "{path}");
        }
        assert_eq!(g.call(READ, "sub", 0, 10), None);
        // Addresses beyond memory.
        g.share.write(0x5C4, 0xFFFF_F000);
        g.share.write(0x5C8, READ);
        assert_eq!(g.share.read(0x5C8), FAILED);
        g.ram.write(PAGE + 8, &(u64::MAX - 5).to_le_bytes());
        g.share.write(0x5C4, PAGE as u32);
        g.share.write(0x5C8, STAT);
        assert_eq!(g.share.read(0x5C8), FAILED);
    }

    #[test]
    fn absent_without_a_folder() {
        let mut share = Share::default();
        share.write(0x5C8, READ);
        assert_eq!((share.read(0x5C0), share.read(0x5C8)), (u32::MAX, u32::MAX));
    }

    #[test]
    fn adds_dropped_files() {
        let g = Guest::new("add");
        let apps = g.dir.join("apps");
        add(&apps, &g.dir.join("secret")).unwrap();
        assert_eq!(fs::read(apps.join("secret")).unwrap(), b"secret");
        add(&apps, &apps.join("a.exe")).unwrap();
        assert_eq!(fs::read(apps.join("a.exe")).unwrap().len(), 5000, "not onto itself");
        fs::create_dir_all(g.dir.join("tool/lib")).unwrap();
        fs::write(g.dir.join("tool/lib/x.dll"), "x").unwrap();
        add(&apps, &g.dir.join("tool")).unwrap();
        assert!(apps.join("tool/lib/x.dll").is_file());
    }
}
