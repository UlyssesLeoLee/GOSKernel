//! Write-Combining MTRR setup for the linear framebuffer.
//!
//! `fbtest.rs` blits ~8MB/frame to the LFB via non-temporal SSE stores
//! (`_mm_stream_si128` / MOVNTDQ), which expect Write-Combining memory
//! to get their intended streaming-store throughput. But the LFB page
//! mapping only sets `PageTableFlags::NO_CACHE` (PCD=1, PWT=0) --
//! against the CPU's default-reset `IA32_PAT` table that selects PAT
//! entry 2, "UC-" (weak uncacheable). UC- is specifically the "let an
//! MTRR upgrade this" type; without a matching MTRR entry the effective
//! type stays plain UC, and MOVNTDQ gets none of its intended benefit.
//!
//! Measured with an isolated probe instance (2026-08-12, real numbers,
//! not estimated -- see `fbtest.rs`'s own PERF/FBF serial telemetry):
//! before this fix, the blit alone was taking ~25-35ms/frame against a
//! busy host (a pile of overlapping cargo builds was running at the
//! time, so treat that as an upper bound, not a clean baseline). After
//! this fix, re-measured on a quiet host: blit dropped to ~17-24ms/frame
//! -- a real, verified ~30% cut, but still 10x+ every other per-frame
//! cost combined (fill+rope+sphere+ring+ui sum to under 2ms in the same
//! clean run). The remaining ~18-20ms floor is not a caching-type
//! problem anymore -- it's most likely QEMU/WHPX's inherent throughput
//! ceiling for writes into this emulated VGA BAR region. Pushing further
//! would mean reducing how many bytes get blitted per frame (dirty-
//! rectangle tracking), not further memory-type tuning. Either way this
//! is the right lever for "the desktop feels laggy" -- not a GPU/CUDA
//! problem, see the ADR-019 slice-0/0.5 session notes for why host CUDA
//! passthrough was ruled out as unrelated to this.

use x86_64::instructions::tlb;
use x86_64::registers::control::{Cr0, Cr0Flags};
use x86_64::registers::model_specific::Msr;

const IA32_MTRRCAP: u32 = 0xFE;
const IA32_MTRR_DEF_TYPE: u32 = 0x2FF;
const MTRR_PHYSBASE0: u32 = 0x200;
const MTRR_PHYSMASK0: u32 = 0x201;
const MTRR_TYPE_WC: u64 = 0x01;
const MTRR_PHYSMASK_VALID: u64 = 1 << 11;
const MTRR_DEF_TYPE_ENABLE: u64 = 1 << 11;

/// Mark `[phys_base, phys_base + len)` as Write-Combining via a free MTRR
/// variable range register.
///
/// Returns `true` on success. Returns `false` -- leaving the mapping at
/// whatever effective type it already had -- if the CPU doesn't support
/// WC MTRRs, firmware left MTRRs globally disabled (out of scope to force
/// system-wide state on for this), no variable register is free, or `len`
/// can't be represented as a naturally-aligned power-of-two range
/// containing `phys_base` within a sane bound. Callers should treat
/// `false` as "the blit will just be slower than it could be", not as a
/// fatal error -- `fbtest.rs`'s framebuffer already works correctly
/// without this, only slowly.
///
/// Single-core only, matching this kernel's current no-SMP scope -- the
/// multi-core MTRR-consistency procedure (Intel SDM 11.11.8) doesn't
/// apply here. Follows the single-CPU MTRR update procedure from SDM
/// 11.11.7: enter no-fill cache mode, flush caches, disable MTRRs while
/// writing the new range, flush again, re-enable.
///
/// # Safety
/// Caller must ensure `[phys_base, phys_base + len)` is a real,
/// dedicated MMIO region (not general RAM already in active use with a
/// different, load-bearing cacheability assumption) -- marking ordinary
/// system RAM as Write-Combining would silently break code that relies
/// on strong memory ordering there.
pub unsafe fn mark_write_combining(phys_base: u64, len: u64) -> bool {
    let mtrrcap = Msr::new(IA32_MTRRCAP).read();
    let vcnt = (mtrrcap & 0xFF) as u32;
    let wc_supported = mtrrcap & (1 << 10) != 0;
    if !wc_supported || vcnt == 0 {
        return false;
    }

    let def_type = Msr::new(IA32_MTRR_DEF_TYPE).read();
    if def_type & MTRR_DEF_TYPE_ENABLE == 0 {
        return false;
    }

    // Smallest power-of-two size >= len that phys_base is itself aligned
    // to -- MTRR variable ranges require base to be a multiple of size.
    let mut size = 4096u64; // MTRR granularity floor is 4KiB
    loop {
        if size >= len && phys_base & (size - 1) == 0 {
            break;
        }
        if size >= (1u64 << 40) {
            return false; // unreasonably large -- bail rather than guess
        }
        size <<= 1;
    }

    let mut free_idx = None;
    for i in 0..vcnt {
        let mask = Msr::new(MTRR_PHYSMASK0 + 2 * i).read();
        if mask & MTRR_PHYSMASK_VALID == 0 {
            free_idx = Some(i);
            break;
        }
    }
    let Some(idx) = free_idx else {
        return false;
    };

    let addr_mask = physical_address_mask();
    let phys_base_reg = (phys_base & addr_mask) | MTRR_TYPE_WC;
    let phys_mask_reg = (!(size - 1) & addr_mask) | MTRR_PHYSMASK_VALID;

    x86_64::instructions::interrupts::without_interrupts(|| {
        let saved_cr0 = Cr0::read();

        // 1. Enter no-fill cache mode + flush before changing memory type.
        Cr0::write(saved_cr0 | Cr0Flags::CACHE_DISABLE);
        core::arch::asm!("wbinvd", options(nostack, preserves_flags));
        tlb::flush_all();

        // 2. Disable MTRRs while the table is being updated.
        Msr::new(IA32_MTRR_DEF_TYPE).write(def_type & !MTRR_DEF_TYPE_ENABLE);

        // 3. Program the new range.
        Msr::new(MTRR_PHYSBASE0 + 2 * idx).write(phys_base_reg);
        Msr::new(MTRR_PHYSMASK0 + 2 * idx).write(phys_mask_reg);

        // 4. Flush again under the new type, then re-enable MTRRs.
        core::arch::asm!("wbinvd", options(nostack, preserves_flags));
        tlb::flush_all();
        Msr::new(IA32_MTRR_DEF_TYPE).write(def_type);

        // 5. Restore normal caching.
        Cr0::write(saved_cr0);
    });

    true
}

/// Bit mask covering the CPU's supported physical address width (CPUID
/// leaf 0x8000_0008, EAX[7:0]), page-aligned -- MTRR PhysBase/PhysMask
/// registers reserve any bit above this width, so leaving them set would
/// produce a #GP on `wrmsr`.
fn physical_address_mask() -> u64 {
    let eax = unsafe { core::arch::x86_64::__cpuid(0x8000_0008) }.eax;
    let width = (eax & 0xFF).clamp(32, 52);
    ((1u64 << width) - 1) & !0xFFFu64
}
