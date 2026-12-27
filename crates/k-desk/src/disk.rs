//! The disk behind the file graph.

use alloc::vec::Vec;

use gos_files::volume::{Disk, Volume, VolumeError, SECTOR};
use gos_files::Store;
use gos_hal::ata::Ata;

struct AtaDisk(Ata);

impl Disk for AtaDisk {
    fn sectors(&self) -> u32 {
        self.0.sectors()
    }

    fn read(&mut self, lba: u32, sector: &mut [u8; SECTOR]) -> bool {
        self.0.read(lba, sector)
    }

    fn write(&mut self, lba: u32, sector: &[u8; SECTOR]) -> bool {
        self.0.write(lba, sector)
    }

    fn flush(&mut self) -> bool {
        self.0.flush()
    }
}

pub struct Mounted {
    disk: AtaDisk,
    volume: Volume,
}

pub enum Backing {
    Mounted { on: Mounted, damaged: bool },
    Absent,
    /// A disk without a GOS volume.  It belongs to someone else.
    Foreign,
    Broken,
}

impl Backing {
    pub fn used(&self) -> Option<(usize, usize)> {
        match self {
            Backing::Mounted { on, .. } => Some(on.volume.used()),
            _ => None,
        }
    }
}

/// The volume is the primary slave; the master is the boot disk, if any.
pub fn mount() -> (Backing, Option<Store>) {
    let Some(ata) = Ata::open(true) else { return (Backing::Absent, None) };
    let mut disk = AtaDisk(ata);
    match Volume::mount(&mut disk) {
        Ok((volume, store, damaged)) => (Backing::Mounted { on: Mounted { disk, volume }, damaged }, store),
        Err(VolumeError::NotGos) => (Backing::Foreign, None),
        Err(_) => (Backing::Broken, None),
    }
}

pub fn sync(backing: &mut Backing, store: &mut Store) -> Result<(), VolumeError> {
    match backing {
        Backing::Mounted { on, .. } => on.volume.sync(&mut on.disk, store),
        _ => Ok(()),
    }
}

// Sector 0 of the volume keeps the colours of the system graph's nodes.
const COLOR_MAGIC: &[u8; 5] = b"GOS\0\x01";
const COLOR_MAX: usize = 128;

pub fn load_colors(backing: &mut Backing) -> Option<Vec<u8>> {
    let Backing::Mounted { on, .. } = backing else { return None };
    let mut sector = [0; SECTOR];
    if !on.disk.read(0, &mut sector) || !sector.starts_with(COLOR_MAGIC) {
        return None;
    }
    let count = usize::from(sector[5]).min(COLOR_MAX);
    Some(sector[6..6 + count].to_vec())
}

pub fn save_colors(backing: &mut Backing, colors: &[u8]) -> bool {
    let Backing::Mounted { on, .. } = backing else { return false };
    let count = colors.len().min(COLOR_MAX);
    let mut sector = [0; SECTOR];
    sector[..5].copy_from_slice(COLOR_MAGIC);
    sector[5] = count as u8;
    sector[6..6 + count].copy_from_slice(&colors[..count]);
    on.disk.write(0, &sector) && on.disk.flush()
}
