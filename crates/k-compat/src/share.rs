//! The folder of programs that the launcher shares, read-only.
//!
//! The device takes the physical address of a request and a command, copies the
//! answer into the request's data page and is done when the write to the port
//! returns.  Elsewhere the ports read as all ones, and there is no share.

use alloc::string::String;
use alloc::vec::Vec;

use gos_compat::{Stat, PAGE};
use x86_64::instructions::port::Port;

use crate::space::device_frame;

const MAGIC_PORT: u16 = 0x5C0;
const REQUEST_PORT: u16 = 0x5C4;
const COMMAND_PORT: u16 = 0x5C8;
const MAGIC: u32 = u32::from_le_bytes(*b"GOSH");
const FAILED: u32 = u32::MAX;

const STAT: u32 = 1;
const READ: u32 = 2;
const LIST: u32 = 3;
const COMMAND_LINE: u32 = 4;

/// Offsets in the request.
const OFFSET: usize = 0;
const DATA: usize = 8;
const WANTED: usize = 16;
const PATH_LEN: usize = 20;
const PATH: usize = 64;
/// Size and time, then a byte that is 1 for a folder.
const STAT_LEN: usize = 17;

pub struct Share {
    request: u64,
    data: u64,
}

fn bytes<'a>(frame: u64) -> &'a mut [u8; PAGE as usize] {
    // SAFETY: only called with the share's own frames, by its exclusive borrower;
    // the device touches them only while the CPU is inside the port write.
    unsafe { &mut *((gos_hal::phys::phys_offset() + frame) as *mut [u8; PAGE as usize]) }
}

fn stat(bytes: &[u8], id: u64) -> Stat {
    let word = |at: usize| u64::from_le_bytes(core::array::from_fn(|i| bytes[at + i]));
    Stat { size: word(0), time: word(8), folder: bytes[16] != 0, id }
}

/// Files need numbers that tell them apart.
fn number(path: &str) -> u64 {
    path.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3)) | 1 << 63
}

impl Share {
    pub fn open() -> Option<Self> {
        // SAFETY: reading an absent device has no effect.
        if unsafe { Port::<u32>::new(MAGIC_PORT).read() } != MAGIC {
            return None;
        }
        Some(Share { request: device_frame()?, data: device_frame()? })
    }

    /// The bytes that the device wrote.
    fn call(&mut self, command: u32, path: &str, offset: u64, wanted: usize) -> Option<&[u8]> {
        if path.len() > PAGE as usize - PATH {
            return None;
        }
        let r = bytes(self.request);
        r[OFFSET..OFFSET + 8].copy_from_slice(&offset.to_le_bytes());
        r[DATA..DATA + 8].copy_from_slice(&self.data.to_le_bytes());
        r[WANTED..WANTED + 4].copy_from_slice(&(wanted as u32).to_le_bytes());
        r[PATH_LEN..PATH_LEN + 4].copy_from_slice(&(path.len() as u32).to_le_bytes());
        r[PATH..PATH + path.len()].copy_from_slice(path.as_bytes());
        // SAFETY: the device is there, and both frames belong to it for now.
        let done = unsafe {
            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            Port::<u32>::new(REQUEST_PORT).write(self.request as u32);
            Port::<u32>::new(COMMAND_PORT).write(command);
            Port::<u32>::new(COMMAND_PORT).read()
        };
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        if done == FAILED { None } else { bytes(self.data).get(..done as usize) }
    }

    /// The program that the launcher was asked to start, if any.
    pub fn command_line(&mut self) -> Option<String> {
        let line = core::str::from_utf8(self.call(COMMAND_LINE, "", 0, PAGE as usize)?).ok()?;
        (!line.is_empty()).then(|| line.into())
    }

    /// `path` is relative to the shared folder, which is itself "".
    pub fn stat(&mut self, path: &str) -> Option<Stat> {
        self.call(STAT, path, 0, PAGE as usize).filter(|b| b.len() == STAT_LEN).map(|b| stat(b, number(path)))
    }

    pub fn read(&mut self, path: &str, at: u64, out: &mut [u8]) -> Option<usize> {
        let mut done = 0;
        while done < out.len() {
            let wanted = (out.len() - done).min(PAGE as usize);
            let got = self.call(READ, path, at + done as u64, wanted)?;
            let n = got.len().min(wanted);
            out[done..done + n].copy_from_slice(&got[..n]);
            done += n;
            if n < wanted {
                break;
            }
        }
        Some(done)
    }

    pub fn list(&mut self, path: &str) -> Option<Vec<(String, Stat)>> {
        let mut out = Vec::new();
        loop {
            // Entries: the stat, the name's length, the name.
            let mut rest = self.call(LIST, path, out.len() as u64, PAGE as usize)?;
            if rest.is_empty() {
                return Some(out);
            }
            while rest.len() > STAT_LEN {
                let len = usize::from(rest[STAT_LEN]);
                let name = core::str::from_utf8(rest.get(STAT_LEN + 1..STAT_LEN + 1 + len)?).ok()?;
                out.push((name.into(), stat(rest, number(name))));
                rest = &rest[STAT_LEN + 1 + len..];
            }
        }
    }
}
