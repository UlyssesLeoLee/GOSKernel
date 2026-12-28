//! The ledger on a disk.
//!
//! Sector 1 holds the superblock; two equal regions follow.  One region is
//! active and only ever appended to.  When it fills up, the current graph is
//! written to the other region and the superblock, one sector, switches over.
//! A crash at any point leaves either the old or the new ledger readable.
//!
//! [`Volume::mount`] accepts only disks already carrying the GOS superblock.
//! Nothing in the kernel formats a disk: `gos-vm` creates the image.

use alloc::vec;
use alloc::vec::Vec;

use crate::ledger::{self, digest, Digest};
use crate::store::Store;

pub const SECTOR: usize = 512;
pub const SUPERBLOCK: u32 = 1;
const FIRST_REGION: u32 = 8;
const MAGIC: &[u8; 8] = b"GOSGRAPH";
const FORMAT: u32 = 1;
/// A ledger longer than this and than four snapshots is rewritten, so that
/// mounting it stays quick.
const LONG_LEDGER: usize = 1024 * 1024;

pub trait Disk {
    fn sectors(&self) -> u32;
    fn read(&mut self, lba: u32, sector: &mut [u8; SECTOR]) -> bool;
    fn write(&mut self, lba: u32, sector: &[u8; SECTOR]) -> bool;
    /// Returns once everything written so far would survive a power cut.
    fn flush(&mut self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeError {
    /// No disk, or one that does not carry a GOS volume.
    NotGos,
    Io,
    /// Even a compacted ledger does not fit.
    Full,
}

pub struct Volume {
    region_sectors: u32,
    generation: u32,
    /// Bytes of ledger in the active region.
    length: usize,
    /// Its length after the last rewrite, if that was in this session.
    snapshot: usize,
}

fn superblock(region_sectors: u32, generation: u32) -> [u8; SECTOR] {
    let mut sector = [0; SECTOR];
    sector[..8].copy_from_slice(MAGIC);
    for (i, v) in [FORMAT, region_sectors, generation].into_iter().enumerate() {
        sector[8 + 4 * i..12 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    let sum = digest(&sector[..20]);
    sector[20..52].copy_from_slice(&sum);
    sector
}

impl Volume {
    /// Lay down an empty volume.
    pub fn format(disk: &mut impl Disk) -> Result<(), VolumeError> {
        let region_sectors = disk.sectors().saturating_sub(FIRST_REGION) / 2;
        if region_sectors == 0 {
            return Err(VolumeError::Full);
        }
        let ok = disk.write(FIRST_REGION, &[0; SECTOR])
            && disk.flush()
            && disk.write(SUPERBLOCK, &superblock(region_sectors, 0))
            && disk.flush();
        ok.then_some(()).ok_or(VolumeError::Io)
    }

    /// Read the volume.  The store is `None` on a freshly formatted disk.  The
    /// flag reports that the ledger ended in a damaged record, which has been
    /// left out.
    pub fn mount(disk: &mut impl Disk) -> Result<(Self, Option<Store>, bool), VolumeError> {
        let mut sector = [0; SECTOR];
        if !disk.read(SUPERBLOCK, &mut sector) {
            return Err(VolumeError::NotGos);
        }
        let field = |i: usize| u32::from_le_bytes(sector[8 + 4 * i..12 + 4 * i].try_into().unwrap_or([0; 4]));
        let (region_sectors, generation) = (field(1), field(2));
        let fits = u64::from(FIRST_REGION) + 2 * u64::from(region_sectors) <= u64::from(disk.sectors());
        if field(0) != FORMAT || region_sectors == 0 || !fits || sector != superblock(region_sectors, generation) {
            return Err(VolumeError::NotGos);
        }
        let mut volume = Volume { region_sectors, generation, length: 0, snapshot: 0 };
        let bytes = volume.read_ledger(disk)?;
        let replay = ledger::replay(&bytes, volume.seed());
        volume.length = replay.length;
        let store = (replay.records > 0).then(|| Store::from_graph(replay.graph, replay.head));
        Ok((volume, store, replay.damaged))
    }

    /// Chain hashes start from the generation, so records left over from an
    /// earlier use of the region can never be taken for current ones.
    fn seed(&self) -> Digest {
        digest(&self.generation.to_le_bytes())
    }

    fn region(&self, generation: u32) -> u32 {
        FIRST_REGION + (generation % 2) * self.region_sectors
    }

    fn capacity(&self) -> usize {
        self.region_sectors as usize * SECTOR
    }

    pub fn used(&self) -> (usize, usize) {
        (self.length, self.capacity())
    }

    fn read_ledger(&self, disk: &mut impl Disk) -> Result<Vec<u8>, VolumeError> {
        let mut bytes = Vec::new();
        let mut sector = [0; SECTOR];
        let mut record = 0;
        for i in 0..self.region_sectors {
            if !disk.read(self.region(self.generation) + i, &mut sector) {
                return Err(VolumeError::Io);
            }
            bytes.extend(sector);
            // Follow the length words to find the end without reading it all.
            while let Some(word) = bytes.get(record..record + 4) {
                match u32::from_le_bytes(word.try_into().unwrap_or([0; 4])) as usize {
                    0 => return Ok(bytes),
                    n if n > self.capacity() => return Ok(bytes),
                    n => record += 4 + n + 32,
                }
            }
        }
        Ok(bytes)
    }

    /// Write `bytes` at `at`, followed by the terminator.  The sector holding
    /// `at` also holds older records, passed in `kept`.
    fn write_at(&self, disk: &mut impl Disk, region: u32, at: usize, kept: &[u8], bytes: &[u8]) -> Result<(), VolumeError> {
        debug_assert_eq!(at % SECTOR, kept.len());
        let mut image = kept.to_vec();
        image.extend(bytes);
        image.extend([0; 4]);
        image.resize(image.len().next_multiple_of(SECTOR), 0);
        let first = region + (at / SECTOR) as u32;
        // Last sector first: until the first one lands, the old terminator holds.
        for (i, chunk) in image.chunks_exact(SECTOR).enumerate().rev() {
            let sector = chunk.try_into().map_err(|_| VolumeError::Io)?;
            if !disk.write(first + i as u32, sector) {
                return Err(VolumeError::Io);
            }
        }
        disk.flush().then_some(()).ok_or(VolumeError::Io)
    }

    /// Make every change so far durable.
    pub fn sync(&mut self, disk: &mut impl Disk, store: &mut Store) -> Result<(), VolumeError> {
        if store.pending().is_empty() && self.length > 0 {
            return Ok(());
        }
        // A new volume, or a store that did not come from it, starts with a
        // snapshot; so does one whose region is full.
        let limit = LONG_LEDGER.max(4 * self.snapshot).min(self.capacity());
        if self.length == 0 || self.length + store.pending().len() + 4 > limit {
            return self.compact(disk, store);
        }
        let region = self.region(self.generation);
        let mut kept = vec![0; self.length % SECTOR];
        if !kept.is_empty() {
            let mut sector = [0; SECTOR];
            if !disk.read(region + (self.length / SECTOR) as u32, &mut sector) {
                return Err(VolumeError::Io);
            }
            let n = kept.len();
            kept.copy_from_slice(&sector[..n]);
        }
        self.write_at(disk, region, self.length, &kept, store.pending())?;
        self.length += store.pending().len();
        store.persisted(None);
        Ok(())
    }

    fn compact(&mut self, disk: &mut impl Disk, store: &mut Store) -> Result<(), VolumeError> {
        let next = Volume { generation: self.generation.wrapping_add(1), length: 0, ..*self };
        let (mut head, mut bytes) = (next.seed(), Vec::new());
        for tx in store.graph().snapshot() {
            ledger::encode(&tx, &mut head, &mut bytes);
        }
        if bytes.len() + 4 > self.capacity() {
            return Err(VolumeError::Full);
        }
        self.write_at(disk, next.region(next.generation), 0, &[], &bytes)?;
        if !disk.write(SUPERBLOCK, &superblock(self.region_sectors, next.generation)) || !disk.flush() {
            return Err(VolumeError::Io);
        }
        *self = Volume { length: bytes.len(), snapshot: bytes.len(), ..next };
        store.persisted(Some(head));
        Ok(())
    }
}
