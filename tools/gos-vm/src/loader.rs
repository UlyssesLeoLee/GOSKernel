//! Takes the place of the UEFI bootloader: puts the kernel ELF into guest
//! memory, builds page tables and hands over a `bootloader_api::BootInfo`.
//!
//! Virtual layout matches what bootloader 0.11.9 was observed to pick for this
//! kernel (PML4 slots 2, 4 and 6), which gos-supervisor and k-vmm rely on
//! being cloned into every domain root.

use bootloader_api::config::BootloaderConfig;
use bootloader_api::info::{MemoryRegion, MemoryRegionKind, MemoryRegions, Optional};
use bootloader_api::BootInfo;

use crate::memory::{Region, PAGE};

const STACK_VIRT: u64 = 2 << 39;
const PHYS_VIRT: u64 = 4 << 39;
const BOOT_INFO_VIRT: u64 = 6 << 39;

/// Physical memory window. Covers RAM plus the framebuffer BAR below 4 GiB.
const PHYS_WINDOW: u64 = 4 << 30;
/// Below this are the VGA text and mode-13h buffers.
const LOW_RESERVED: u64 = 1 << 20;

const PRESENT: u64 = 1;
const WRITABLE: u64 = 1 << 1;
const HUGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

const EM_X86_64: u16 = 62;
const ET_EXEC: u16 = 2;
const PT_LOAD: u32 = 1;
const PT_TLS: u32 = 7;

/// Register values for the first instruction.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub rip: u64,
    pub rsp: u64,
    pub rdi: u64,
    pub cr3: u64,
}

struct Segment {
    vaddr: u64,
    mem_len: u64,
    file: std::ops::Range<usize>,
    flags: u64,
}

struct Kernel<'a> {
    bytes: &'a [u8],
    entry: u64,
    segments: Vec<Segment>,
    stack_len: u64,
}

fn slice(b: &[u8], off: u64, len: u64) -> Result<&[u8], String> {
    let end = off.checked_add(len).filter(|&e| e <= b.len() as u64);
    end.map(|e| &b[off as usize..e as usize]).ok_or_else(|| "kernel ELF is truncated".into())
}

fn int(b: &[u8], off: u64, len: u64) -> Result<u64, String> {
    let mut v = [0; 8];
    v[..len as usize].copy_from_slice(slice(b, off, len)?);
    Ok(u64::from_le_bytes(v))
}

fn parse(bytes: &[u8]) -> Result<Kernel<'_>, String> {
    if slice(bytes, 0, 6)? != b"\x7fELF\x02\x01" || int(bytes, 18, 2)? as u16 != EM_X86_64 {
        return Err("kernel is not an x86_64 ELF file".into());
    }
    if int(bytes, 16, 2)? as u16 != ET_EXEC {
        return Err("kernel must be linked at a fixed address (ET_EXEC)".into());
    }
    let (phoff, shoff) = (int(bytes, 32, 8)?, int(bytes, 40, 8)?);
    let (phnum, shnum, shstr) = (int(bytes, 56, 2)?, int(bytes, 60, 2)?, int(bytes, 62, 2)?);

    let mut segments = Vec::new();
    for i in 0..phnum {
        let ph = slice(bytes, phoff.saturating_add(i * 56), 56)?;
        let kind = int(ph, 0, 4)? as u32;
        if kind == PT_TLS {
            return Err("kernel uses thread-local storage, which is not supported".into());
        }
        let (perm, mem_len) = (int(ph, 4, 4)?, int(ph, 40, 8)?);
        if kind != PT_LOAD || mem_len == 0 {
            continue;
        }
        let (off, vaddr, file_len) = (int(ph, 8, 8)?, int(ph, 16, 8)?, int(ph, 32, 8)?);
        slice(bytes, off, file_len)?;
        if file_len > mem_len || vaddr.checked_add(mem_len).is_none() {
            return Err("kernel ELF has a malformed segment".into());
        }
        let mut flags = PRESENT;
        if perm & 2 != 0 {
            flags |= WRITABLE;
        }
        if perm & 1 == 0 {
            flags |= NO_EXECUTE;
        }
        segments.push(Segment {
            vaddr,
            mem_len,
            file: off as usize..(off + file_len) as usize,
            flags,
        });
    }
    if segments.is_empty() {
        return Err("kernel ELF has no loadable segments".into());
    }

    let section = |i: u64| slice(bytes, shoff.saturating_add(i * 64), 64);
    let names = int(section(shstr)?, 24, 8)?;
    let mut config = None;
    for i in 0..shnum {
        let sh = section(i)?;
        let name = names.saturating_add(int(sh, 0, 4)?);
        const WANTED: &[u8] = b".bootloader-config\0";
        if slice(bytes, name, WANTED.len() as u64) == Ok(WANTED) {
            config = Some(slice(bytes, int(sh, 24, 8)?, int(sh, 32, 8)?)?);
        }
    }
    let config = config.ok_or("no .bootloader-config section: is this the GOS kernel?")?;
    let config = BootloaderConfig::deserialize(config)
        .map_err(|e| format!("incompatible bootloader config: {e}"))?;

    Ok(Kernel {
        bytes,
        entry: int(bytes, 24, 8)?,
        segments,
        stack_len: config.kernel_stack_size.next_multiple_of(PAGE),
    })
}

/// Bump allocator and page-table builder over guest RAM.
struct Builder<'a> {
    ram: &'a Region,
    next: u64,
    pml4: u64,
}

impl Builder<'_> {
    fn alloc(&mut self, len: u64) -> Result<u64, String> {
        let at = self.next;
        self.next += len.next_multiple_of(PAGE);
        if self.next > self.ram.len() as u64 {
            return Err("not enough guest memory for the kernel; raise --memory".into());
        }
        Ok(at)
    }

    /// Entry address for `virt` in the table at `level` (4 = PML4), creating
    /// intermediate tables on the way.
    fn entry(&mut self, virt: u64, level: u32) -> Result<u64, String> {
        let mut table = self.pml4;
        for l in (level + 1..=4).rev() {
            let at = table + ((virt >> (12 + 9 * (l - 1))) & 0x1FF) * 8;
            let mut e = self.ram.read_u64(at);
            if e & PRESENT == 0 {
                e = self.alloc(PAGE)? | PRESENT | WRITABLE;
                self.ram.write_u64(at, e);
            }
            table = e & ADDR_MASK;
        }
        Ok(table + ((virt >> (12 + 9 * (level - 1))) & 0x1FF) * 8)
    }

    /// Map 4 KiB pages. Where two segments share a page, permissions merge.
    fn map(&mut self, virt: u64, phys: u64, len: u64, flags: u64) -> Result<(), String> {
        for off in (0..len).step_by(PAGE as usize) {
            let at = self.entry(virt + off, 1)?;
            let old = self.ram.read_u64(at);
            let mut new = (phys + off) | flags;
            if old & PRESENT != 0 {
                new |= old & WRITABLE;
                new &= !NO_EXECUTE | old;
            }
            self.ram.write_u64(at, new);
        }
        Ok(())
    }
}

/// Field-for-field image of `MemoryRegions`, whose fields are private. Used
/// because the slice lives at a guest address that is meaningless on the host.
#[repr(C)]
struct RawRegions {
    ptr: u64,
    len: u64,
}

pub fn load(kernel: &[u8], ram: &Region) -> Result<Entry, String> {
    let k = parse(kernel)?;
    let mut b = Builder { ram, next: LOW_RESERVED, pml4: LOW_RESERVED };
    b.alloc(PAGE)?; // the PML4 itself

    // Kernel image: physically contiguous, mapped where it was linked.
    let image_virt = k.segments.iter().map(|s| s.vaddr).min().unwrap() & !(PAGE - 1);
    let image_end = k.segments.iter().map(|s| s.vaddr + s.mem_len).max().unwrap();
    let image_phys = b.alloc(image_end - image_virt)?;
    for s in &k.segments {
        // The region starts zeroed, which takes care of .bss.
        ram.write(image_phys + (s.vaddr - image_virt), &k.bytes[s.file.clone()]);
        let first = s.vaddr & !(PAGE - 1);
        let len = (s.vaddr + s.mem_len).next_multiple_of(PAGE) - first;
        b.map(first, image_phys + (first - image_virt), len, s.flags)?;
    }

    // Stack, with the page below left unmapped as a guard.
    let stack_phys = b.alloc(k.stack_len)?;
    let stack_virt = STACK_VIRT + PAGE;
    b.map(stack_virt, stack_phys, k.stack_len, PRESENT | WRITABLE | NO_EXECUTE)?;

    for off in (0..PHYS_WINDOW).step_by(2 << 20) {
        let at = b.entry(PHYS_VIRT + off, 2)?;
        ram.write_u64(at, off | PRESENT | WRITABLE | HUGE | NO_EXECUTE);
    }

    let info_phys = b.alloc(PAGE)?;
    b.map(BOOT_INFO_VIRT, info_phys, PAGE, PRESENT | WRITABLE | NO_EXECUTE)?;

    // Everything handed out so far belongs to the loader; the rest is free.
    let regions = [
        MemoryRegion { start: 0, end: b.next, kind: MemoryRegionKind::Bootloader },
        MemoryRegion { start: b.next, end: ram.len() as u64, kind: MemoryRegionKind::Usable },
    ];
    let regions_off = size_of::<BootInfo>().next_multiple_of(16) as u64;
    assert!(regions_off + size_of_val(&regions) as u64 <= PAGE);
    for (i, r) in regions.into_iter().enumerate() {
        let at = info_phys + regions_off + (i * size_of::<MemoryRegion>()) as u64;
        ram.write_value(at, r);
    }

    let raw = RawRegions { ptr: BOOT_INFO_VIRT + regions_off, len: regions.len() as u64 };
    // SAFETY: both types are repr(C) pointer + usize on a 64-bit host (size is
    // checked by transmute). The result is only copied out, never dereferenced.
    let raw: MemoryRegions = unsafe { std::mem::transmute(raw) };
    let mut info = BootInfo::new(raw);
    info.physical_memory_offset = Optional::Some(PHYS_VIRT);
    info.kernel_addr = image_phys;
    info.kernel_len = image_end - image_virt;
    ram.write_value(info_phys, info);

    Ok(Entry {
        rip: k.entry,
        // As if reached by `call`: 16-byte aligned plus a return slot.
        rsp: stack_virt + k.stack_len - 8,
        rdi: BOOT_INFO_VIRT,
        cr3: b.pml4,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(v: &mut [u8], off: usize, x: u64, len: usize) {
        v[off..off + len].copy_from_slice(&x.to_le_bytes()[..len]);
    }

    /// Two segments sharing a page, plus the config section.
    fn tiny_elf() -> Vec<u8> {
        let config = BootloaderConfig::new_default().serialize();
        let mut e = vec![0u8; 0x1000];
        e[..6].copy_from_slice(b"\x7fELF\x02\x01");
        put(&mut e, 16, ET_EXEC as u64, 2);
        put(&mut e, 18, EM_X86_64 as u64, 2);
        put(&mut e, 24, 0xFFFF_FFFF_8000_0800, 8);
        put(&mut e, 32, 64, 8);
        put(&mut e, 40, 0x400, 8);
        put(&mut e, 56, 2, 2);
        put(&mut e, 60, 2, 2);
        put(&mut e, 62, 0, 2);
        for (i, (perm, off, va, flen, mlen)) in [
            (5u64, 0x800u64, 0xFFFF_FFFF_8000_0800u64, 0x10u64, 0x10u64),
            (6, 0x900, 0xFFFF_FFFF_8000_0900, 0x10, 0x2000),
        ]
        .into_iter()
        .enumerate()
        {
            let p = 64 + i * 56;
            put(&mut e, p, PT_LOAD as u64, 4);
            put(&mut e, p + 4, perm, 4);
            for (f, x) in [(8, off), (16, va), (32, flen), (40, mlen)] {
                put(&mut e, p + f, x, 8);
            }
        }
        e[0x800..0x810].fill(0xAA);
        e[0x900..0x910].fill(0xBB);
        e[0x601..0x614].copy_from_slice(b".bootloader-config\0");
        put(&mut e, 0x400 + 24, 0x600, 8); // section 0 doubles as .shstrtab
        put(&mut e, 0x440, 1, 4);
        put(&mut e, 0x440 + 24, 0x700, 8);
        put(&mut e, 0x440 + 32, config.len() as u64, 8);
        e[0x700..0x700 + config.len()].copy_from_slice(&config);
        e
    }

    /// Walk the page tables like the CPU would: (physical address, leaf entry).
    fn walk(ram: &Region, cr3: u64, virt: u64) -> Option<(u64, u64)> {
        let mut table = cr3;
        for level in (1..=4).rev() {
            let shift = 12 + 9 * (level - 1);
            let e = ram.read_u64(table + ((virt >> shift) & 0x1FF) * 8);
            if e & PRESENT == 0 {
                return None;
            }
            if level == 1 || e & HUGE != 0 {
                let mask = (1u64 << shift) - 1;
                return Some(((e & ADDR_MASK & !mask) | (virt & mask), e));
            }
            table = e & ADDR_MASK;
        }
        unreachable!()
    }

    fn check_boot_info(ram: &Region, e: &Entry) {
        let (phys, _) = walk(ram, e.cr3, e.rdi).unwrap();
        let mut raw = std::mem::MaybeUninit::<BootInfo>::uninit();
        let mut buf = vec![0u8; size_of::<BootInfo>()];
        ram.read(phys, &mut buf);
        // SAFETY: bytes of a BootInfo written by `load`.
        let info = unsafe {
            raw.as_mut_ptr().cast::<u8>().copy_from(buf.as_ptr(), buf.len());
            raw.assume_init()
        };
        assert_eq!(info.physical_memory_offset, Optional::Some(PHYS_VIRT));
        // SAFETY: same size and layout, see RawRegions.
        let r: RawRegions = unsafe { std::mem::transmute(info.memory_regions) };
        assert_eq!(r.len, 2);
        let at = walk(ram, e.cr3, r.ptr).unwrap().0;
        let usable_start = ram.read_u64(at + 24);
        assert_eq!(ram.read_u64(at + 8), usable_start, "regions are contiguous");
        assert_eq!(ram.read_u64(at + 32), ram.len() as u64);
        // Nothing the CPU needs may sit in memory reported as free.
        assert!(phys < usable_start && e.cr3 < usable_start);
        assert!(walk(ram, e.cr3, e.rsp).unwrap().0 < usable_start);
        assert!(walk(ram, e.cr3, e.rip).unwrap().0 < usable_start);
    }

    #[test]
    fn maps_segments_stack_and_boot_info() {
        let ram = Region::new(0, 16 << 20);
        let e = load(&tiny_elf(), &ram).unwrap();
        let (code, leaf) = walk(&ram, e.cr3, e.rip).unwrap();
        assert_eq!(ram.read_u64(code), 0xAAAA_AAAA_AAAA_AAAA);
        assert_eq!(leaf & NO_EXECUTE, 0, "shared page stays executable");
        assert_ne!(leaf & WRITABLE, 0, "shared page stays writable");
        let (bss, leaf) = walk(&ram, e.cr3, 0xFFFF_FFFF_8000_2000).unwrap();
        assert_eq!(ram.read_u64(bss), 0);
        assert_ne!(leaf & NO_EXECUTE, 0);
        assert_eq!(e.rsp % 16, 8);
        assert!(walk(&ram, e.cr3, STACK_VIRT).is_none(), "guard page");
        let vram = crate::video::VRAM_BASE;
        assert_eq!(walk(&ram, e.cr3, PHYS_VIRT + vram).unwrap().0, vram);
        check_boot_info(&ram, &e);
    }

    #[test]
    fn rejects_bad_input_without_panicking() {
        let ram = Region::new(0, 16 << 20);
        let good = tiny_elf();
        assert!(load(b"MZ", &ram).is_err());
        for cut in [10, 70, 0x420, 0x710, 0x905] {
            assert!(load(&good[..cut], &ram).is_err(), "cut at {cut:#x}");
        }
        let small = Region::new(0, 0x10_4000);
        assert!(load(&good, &small).unwrap_err().contains("--memory"));
    }

    /// Runs only when pointed at a built kernel, as CI does.
    #[test]
    fn loads_the_real_kernel() {
        let Ok(path) = std::env::var("GOS_TEST_KERNEL") else {
            eprintln!("skipped: GOS_TEST_KERNEL not set");
            return;
        };
        let elf = std::fs::read(path).unwrap();
        let ram = Region::new(0, 256 << 20);
        let e = load(&elf, &ram).unwrap();
        assert_eq!(walk(&ram, e.cr3, e.rip).unwrap().1 & NO_EXECUTE, 0);
        check_boot_info(&ram, &e);
    }
}
