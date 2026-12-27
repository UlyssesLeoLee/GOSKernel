//! An ATA disk on the primary channel's slave position, backed by a host file.
//!
//! Programmed I/O with 28-bit addresses, one interrupt-free sector at a time:
//! what `gos_hal::ata` uses.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use gos_files::volume::{Disk, Volume, SECTOR, SUPERBLOCK};

/// Size of a new disk.  Room for two copies of the file graph and its history.
const NEW_DISK: u64 = 12 << 20;

const READY: u8 = 0x50;
const REQUEST: u8 = 0x08;
const ERROR: u8 = 0x01;

pub struct Ata {
    file: Option<File>,
    sectors: u32,
    /// Registers 0x1F2 to 0x1F6: count, address, drive.
    regs: [u8; 5],
    error: bool,
    buffer: [u8; SECTOR],
    /// Next byte of the transfer; `SECTOR` when idle.
    at: usize,
    writing: bool,
    /// Sectors still to come after the one in the buffer.
    left: u32,
}

impl Ata {
    pub fn new(file: Option<File>) -> std::io::Result<Self> {
        let bytes = file.as_ref().map_or(Ok(0), |f| f.metadata().map(|m| m.len()))?;
        Ok(Ata {
            file,
            sectors: (bytes / SECTOR as u64).min(1 << 28) as u32,
            regs: [0; 5],
            error: false,
            buffer: [0; SECTOR],
            at: SECTOR,
            writing: false,
            left: 0,
        })
    }

    fn slave_selected(&self) -> bool {
        self.regs[4] & 0x10 != 0
    }

    fn lba(&self) -> u32 {
        u32::from_le_bytes([self.regs[1], self.regs[2], self.regs[3], self.regs[4] & 0x0F])
    }

    fn status(&self) -> u8 {
        if self.file.is_none() {
            0xFF // nothing drives the bus
        } else if !self.slave_selected() {
            0 // no master
        } else {
            READY | if self.at < SECTOR { REQUEST } else { 0 } | if self.error { ERROR } else { 0 }
        }
    }

    pub fn read(&mut self, port: u16, size: u8) -> u32 {
        if self.file.is_none() {
            return u32::MAX;
        }
        match port {
            0x1F0 => self.data(size, None),
            0x1F1 => u32::from(self.error) << 2,
            0x1F2..=0x1F6 => self.regs[usize::from(port - 0x1F2)].into(),
            _ => self.status().into(),
        }
    }

    pub fn write(&mut self, port: u16, size: u8, val: u32) {
        if self.file.is_none() {
            return;
        }
        match port {
            0x1F0 => {
                self.data(size, Some(val));
            }
            0x1F2..=0x1F6 => self.regs[usize::from(port - 0x1F2)] = val as u8,
            0x1F7 if self.slave_selected() => self.command(val as u8),
            _ => {}
        }
    }

    fn command(&mut self, command: u8) {
        (self.error, self.at, self.writing) = (false, SECTOR, false);
        self.left = match self.regs[0] {
            0 => 256,
            n => n.into(),
        };
        match command {
            0xEC => {
                self.buffer = [0; SECTOR];
                self.buffer[98..100].copy_from_slice(&0x0200u16.to_le_bytes()); // LBA supported
                self.buffer[120..124].copy_from_slice(&self.sectors.to_le_bytes());
                for (i, b) in b"OG SIVTRAU LIDKS".iter().enumerate() {
                    self.buffer[54 + i] = *b; // each word's bytes are swapped
                }
                (self.regs[1], self.regs[2], self.regs[3]) = (0, 0, 0);
                (self.left, self.at) = (0, 0);
            }
            0x20 | 0x21 => self.next_read(),
            0x30 | 0x31 => (self.writing, self.at) = (true, 0),
            0xE7 => self.error = !self.flush(),
            _ => self.error = true,
        }
    }

    /// Fetch the next sector of a read command, if there is one.
    fn next_read(&mut self) {
        if self.left == 0 {
            return;
        }
        let mut sector = [0; SECTOR];
        if self.transfer(|disk, lba| disk.read(lba, &mut sector)) {
            (self.buffer, self.at) = (sector, 0);
        }
    }

    /// One sector at the current address; then step on.
    fn transfer(&mut self, f: impl FnOnce(&mut Image, u32) -> bool) -> bool {
        let lba = self.lba();
        let done = self.file.as_ref().is_some_and(|file| f(&mut Image { file, sectors: self.sectors }, lba));
        self.error = !done;
        self.left -= 1;
        let [a, b, c, d] = (lba + 1).to_le_bytes();
        (self.regs[1], self.regs[2], self.regs[3]) = (a, b, c);
        self.regs[4] = self.regs[4] & 0xF0 | d & 0x0F;
        done
    }

    fn data(&mut self, size: u8, val: Option<u32>) -> u32 {
        let Some(bytes) = self.buffer.get_mut(self.at..self.at + usize::from(size)) else { return 0 };
        if val.is_some() != self.writing {
            return 0;
        }
        let mut word = [0; 4];
        match val {
            Some(v) => bytes.copy_from_slice(&v.to_le_bytes()[..bytes.len()]),
            None => word[..bytes.len()].copy_from_slice(bytes),
        }
        self.at += usize::from(size);
        if self.at == SECTOR {
            if self.writing {
                let sector = self.buffer;
                let more = self.transfer(|disk, lba| disk.write(lba, &sector)) && self.left > 0;
                self.at = if more { 0 } else { SECTOR };
            } else {
                self.next_read();
            }
        }
        u32::from_le_bytes(word)
    }

    fn flush(&self) -> bool {
        self.file.as_ref().is_some_and(|f| f.sync_data().is_ok())
    }
}

struct Image<'a> {
    file: &'a File,
    sectors: u32,
}

impl Image<'_> {
    fn seek(&mut self, lba: u32) -> bool {
        lba < self.sectors && self.file.seek(SeekFrom::Start(u64::from(lba) * SECTOR as u64)).is_ok()
    }
}

impl Disk for Image<'_> {
    fn sectors(&self) -> u32 {
        self.sectors
    }

    fn read(&mut self, lba: u32, sector: &mut [u8; SECTOR]) -> bool {
        self.seek(lba) && self.file.read_exact(sector).is_ok()
    }

    fn write(&mut self, lba: u32, sector: &[u8; SECTOR]) -> bool {
        self.seek(lba) && self.file.write_all(sector).is_ok()
    }

    fn flush(&mut self) -> bool {
        self.file.sync_data().is_ok()
    }
}

/// Open the disk at `path`, creating it if there is none.  An existing file is
/// never formatted.
pub fn open(path: &Path) -> Result<File, String> {
    let failed = |e: std::io::Error| format!("cannot open the disk {}: {e}", path.display());
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path).map_err(failed)?;
    // A machine that has just rebooted may take a moment to let go of it.
    for _ in 0..50 {
        match file.try_lock() {
            Ok(()) => return prepare(file).map_err(|e| format!("{e}: {}", path.display())),
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(std::fs::TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
    Err(format!("the disk {} is in use by another GOS", path.display()))
}

fn prepare(file: File) -> Result<File, String> {
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length == 0 {
        file.set_len(NEW_DISK).map_err(|e| format!("cannot create the disk: {e}"))?;
        let mut image = Image { file: &file, sectors: (NEW_DISK / SECTOR as u64) as u32 };
        Volume::format(&mut image).map_err(|_| "cannot format the new disk".to_string())?;
    } else if length < (u64::from(SUPERBLOCK) + 1) * SECTOR as u64 {
        return Err("too small to be a GOS disk".into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("gos-vm-test-{}-{name}.img", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Issue a command the way `gos_hal::ata` does.
    fn command(d: &mut Ata, lba: u32, command: u8) {
        d.write(0x1F6, 1, 0xF0 | lba >> 24);
        d.write(0x1F2, 1, 1);
        for i in 0..3u16 {
            d.write(0x1F3 + i, 1, lba >> (8 * i) & 0xFF);
        }
        d.write(0x1F7, 1, command.into());
    }

    #[test]
    fn a_new_disk_is_a_volume_and_keeps_what_is_written() {
        let path = scratch("new");
        {
            let mut d = Ata::new(Some(open(&path).unwrap())).unwrap();
            command(&mut d, 0, 0xEC);
            let words: Vec<u32> = (0..128).map(|_| d.read(0x1F0, 4)).collect();
            assert_eq!(words[30] as u64 * SECTOR as u64, NEW_DISK);
            assert_eq!(d.read(0x1F7, 1) as u8, READY, "transfer over");

            command(&mut d, 1, 0x20);
            assert_eq!(d.read(0x1F0, 4).to_le_bytes(), *b"GOSG");

            command(&mut d, 77, 0x30);
            assert_eq!(d.read(0x1F7, 1) as u8, READY | REQUEST);
            (0..128u32).for_each(|i| d.write(0x1F0, 4, i * 3));
            command(&mut d, 0, 0xE7);
            assert_eq!(d.read(0x1F7, 1) as u8, READY);
        }
        let mut d = Ata::new(Some(open(&path).unwrap())).unwrap();
        command(&mut d, 77, 0x20);
        assert!((0..256u32).all(|i| d.read(0x1F0, 2) == if i % 2 == 0 { i / 2 * 3 } else { 0 }));
        let end = d.sectors;
        command(&mut d, end, 0x20);
        assert_eq!(d.read(0x1F7, 1) as u8, READY | ERROR, "past the end");
        drop(d);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_foreign_file_is_left_alone() {
        let path = scratch("foreign");
        std::fs::write(&path, [7; 4096]).unwrap();
        drop(open(&path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), [7; 4096]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn absence_shows_in_the_status() {
        let mut none = Ata::new(None).unwrap();
        assert_eq!(none.read(0x1F7, 1) as u8, 0xFF);
    }
}
