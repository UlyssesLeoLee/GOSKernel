//! A program's address space: page tables with the kernel's own mappings, out of
//! the program's reach, and the lowest 512 GiB for the program.

use gos_compat::{Space, EXEC, PAGE, READ, TOP, WRITE};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{PhysFrame, Size4KiB};
use x86_64::PhysAddr;

const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
/// Ours: the entry holds a page although the program may not touch it now.
const HELD: u64 = 1 << 9;
const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS: u64 = 0x000F_FFFF_FFFF_F000;

/// Frames that programs leave to the kernel.
const RESERVE: usize = 1024;

type Table = [u64; 512];

fn window(phys: u64) -> *mut u8 {
    (gos_hal::phys::phys_offset() + phys) as *mut u8
}

/// A zeroed frame, unless too few would be left.
fn take() -> Option<u64> {
    let frame = {
        let mut allocator = k_pmm::allocator().lock();
        if allocator.free_frames() <= RESERVE {
            return None;
        }
        allocator.alloc_frame()?.start_address().as_u64()
    };
    // SAFETY: the frame is ours alone, and the window maps all memory.
    unsafe { window(frame).write_bytes(0, PAGE as usize) };
    Some(frame)
}

fn give_back(phys: u64) {
    k_pmm::allocator().lock().dealloc_frame(PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(phys)));
}

/// Frames that programs could still get.
pub fn available() -> usize {
    k_pmm::allocator().lock().free_frames().saturating_sub(RESERVE)
}

/// A frame below 4 GiB for a device to read and write; it is never freed.
pub fn device_frame() -> Option<u64> {
    let frame = take()?;
    if frame >> 32 == 0 {
        return Some(frame);
    }
    give_back(frame);
    None
}

/// Physical address of the top-level table.
pub struct PageSpace(u64);

impl PageSpace {
    pub fn new() -> Option<Self> {
        let root = take()?;
        let kernel = Cr3::read().0.start_address().as_u64();
        // SAFETY: `root` is ours; the active table is only read.  Both are whole
        // tables inside the window.
        let (new, old) = unsafe { (&mut *window(root).cast::<Table>(), &*window(kernel).cast::<Table>()) };
        for (new, old) in new.iter_mut().zip(old).skip(1) {
            // Whatever ring 3 can reach belongs to someone else.
            *new = if old & USER == 0 { *old } else { 0 };
        }
        Some(PageSpace(root))
    }

    pub fn root(&self) -> u64 {
        self.0
    }

    /// The last-level entry for `va`, with the tables above it if `make`.
    fn entry(&mut self, va: u64, make: bool) -> Option<&mut u64> {
        if va >= TOP {
            return None;
        }
        let mut table = self.0;
        for level in [39, 30, 21] {
            // SAFETY: a table of this space; nothing else refers to it.
            let entry = unsafe { &mut (*window(table).cast::<Table>())[(va >> level & 511) as usize] };
            if *entry & PRESENT == 0 {
                if !make {
                    return None;
                }
                *entry = take()? | PRESENT | WRITABLE | USER;
            }
            table = *entry & ADDRESS;
        }
        // SAFETY: as above; the borrow of `self` keeps it unique.
        Some(unsafe { &mut (*window(table).cast::<Table>())[(va >> 12 & 511) as usize] })
    }

    /// Free a table and everything below it.
    fn free(table: u64, level: u32) {
        // SAFETY: a table of a space that is going away.
        for entry in unsafe { &*window(table).cast::<Table>() } {
            if level == 0 && entry & HELD != 0 {
                give_back(entry & ADDRESS);
            } else if level > 0 && entry & PRESENT != 0 {
                Self::free(entry & ADDRESS, level - 1);
            }
        }
        give_back(table);
    }
}

fn bits(access: u8) -> u64 {
    let mut bits = HELD;
    if access & (READ | WRITE | EXEC) != 0 {
        bits |= PRESENT | USER;
    }
    if access & WRITE != 0 {
        bits |= WRITABLE;
    }
    if access & EXEC == 0 {
        bits |= NO_EXECUTE;
    }
    bits
}

fn page<'a>(entry: u64) -> &'a mut [u8; PAGE as usize] {
    // SAFETY: callers pass an entry of a space they have borrowed; its frame
    // belongs to that space, whose program is not running.
    unsafe { &mut *window(entry & ADDRESS).cast() }
}

// No TLB entry has to be flushed: a program only runs after its root was loaded.
impl Space for PageSpace {
    fn page(&mut self, va: u64) -> Option<&mut [u8; PAGE as usize]> {
        self.entry(va, false).filter(|e| **e & HELD != 0).map(|e| page(*e))
    }

    fn map(&mut self, va: u64, access: u8) -> Option<&mut [u8; PAGE as usize]> {
        let entry = self.entry(va, true)?;
        if *entry & HELD == 0 {
            *entry = take()?;
        }
        *entry = *entry & ADDRESS | bits(access);
        Some(page(*entry))
    }

    fn protect(&mut self, va: u64, access: u8) {
        if let Some(entry) = self.entry(va, false).filter(|e| **e & HELD != 0) {
            *entry = *entry & ADDRESS | bits(access);
        }
    }

    fn unmap(&mut self, va: u64) {
        if let Some(entry) = self.entry(va, false).filter(|e| **e & HELD != 0) {
            give_back(*entry & ADDRESS);
            *entry = 0;
        }
    }
}

impl Drop for PageSpace {
    fn drop(&mut self) {
        // SAFETY: the root is ours and not loaded: `cpu::run` always goes back
        // to the kernel's tables.
        let own = unsafe { (*window(self.0).cast::<Table>())[0] };
        if own & PRESENT != 0 {
            Self::free(own & ADDRESS, 2);
        }
        give_back(self.0);
    }
}
