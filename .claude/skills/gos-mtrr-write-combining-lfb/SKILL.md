---
name: gos-mtrr-write-combining-lfb
description: When a non-temporal SIMD blit (MOVNTDQ/_mm_stream_si128) to a memory-mapped framebuffer is slow despite PageTableFlags::NO_CACHE, check whether an MTRR marks the physical range Write-Combining -- PCD-only paging selects PAT entry "UC-" (weak), which needs an MTRR override to become WC; without one it silently stays plain UC and MOVNTDQ gets no streaming benefit.
---

# MTRR Write-Combining for a Non-Temporal Framebuffer Blit

## The rule

If code uses `_mm_stream_si128`/MOVNTDQ to blit into a `PageTableFlags::NO_CACHE`-mapped MMIO region and it's still slow, don't assume the SIMD approach is wrong -- check the *effective* memory type. `NO_CACHE` alone sets only PCD (bit 4), leaving PWT (bit 3) and the PAT bit (bit 7) at 0. Against the CPU's default-reset `IA32_PAT` table, that PTE combination selects PAT entry 2, "UC-" (weak uncacheable) -- specifically the type that lets an MTRR variable range register *upgrade* the effective type. Without a matching MTRR entry for that physical range, it stays plain UC and MOVNTDQ streaming stores get none of their intended benefit.

Fix: arm one MTRR variable range register (IA32_MTRRCAP 0xFE for capability/count, IA32_MTRR_DEF_TYPE 0x2FF for global enable, PhysBase/PhysMask pairs at 0x200+2n/0x201+2n) marking the physical range Write-Combining (type 0x01). Requires the base to be aligned to a power-of-two size that covers the whole range -- PCI BARs are usually generously aligned already. Follow the SDM 11.11.7 single-CPU update procedure: disable interrupts, enter no-fill cache mode (CR0.CD=1) + WBINVD + TLB flush, disable MTRRs while writing the new entry, WBINVD + TLB flush again, re-enable MTRRs, restore CR0. Fail open -- if the CPU lacks WC MTRR support, firmware left MTRRs disabled, or no variable register is free, just leave the mapping as-is (slower, still correct) rather than erroring.

## Why it's non-obvious

The SIMD instruction choice (`_mm_stream_si128`) looks correct and IS the right instruction -- the bug is entirely in a page-table flag that looks unrelated (`NO_CACHE` reads as "disable caching," not "select a specific PAT slot that happens to be MTRR-overridable"). Nothing about the symptom (slow blit) points at MTRRs; the only way to notice is measuring per-section frame timing and finding the blit step dominates by 10x+ over everything else combined.

## GOSKernel context

`crates/gos-kernel/src/mtrr.rs` implements this; `crates/gos-kernel/src/fbtest.rs::setup_framebuffer` calls `crate::mtrr::mark_write_combining(lfb_phys, bytes)` right after mapping the LFB. The `x86_64` crate (0.14.13) has no dedicated MTRR wrapper -- use the generic `Msr::new(addr)` type for the raw MSR reads/writes.

## From this session

Measured via an isolated probe QEMU instance (see `gos-isolated-probe-serial-capture` skill) with real `PERF`/`FBF` serial telemetry: before the fix, the LFB blit alone took ~25-35ms/frame against a ~1920x1080 framebuffer, while every other per-frame cost (fill+rope+sphere+ring+ui) summed to under 3ms. After arming the MTRR: ~17-24ms/frame, a real ~30% cut. The remaining floor is QEMU/WHPX's own MMIO throughput ceiling for that emulated VGA BAR, not a caching-type problem anymore.
