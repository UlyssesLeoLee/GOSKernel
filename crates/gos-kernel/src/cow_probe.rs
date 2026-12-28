//! ADR-019 §二 (fork-a) — one-shot proof that `k_vmm`'s copy-on-write
//! mechanism (`fork_cow_range` / `resolve_cow_write_fault`) actually
//! works: two isolated domains sharing one physical frame read-only, a
//! write from one domain resolved into a private copy, leaving the
//! other domain's view of the page unchanged -- and, once that side's
//! fault is resolved too, the refcount-driven "last owner promotes in
//! place instead of copying" path also exercised.
//!
//! Ring0-only -- no ring3 excursion, no naked asm. CoW page-fault
//! resolution works identically regardless of privilege level, so this
//! probe verifies the page-table mechanics in isolation from ADR-019
//! §五's separate (and still unresolved) ring3-entry work.
//!
//! Deliberately calls `k_vmm::resolve_cow_write_fault` directly instead
//! of triggering a real `#PF` -- `k-idt`'s trap normalizer is NOT wired
//! to call it yet. That wiring is a small, well-scoped follow-up once
//! this mechanism is reviewed; skipping straight to it here would touch
//! the one piece of shared, always-live code in this whole feature
//! before the mechanism it would be gating is even proven, mirroring
//! exactly the mistake ADR-019 §五-5's reverted attempt made (production
//! wiring before the mechanism was proven in isolation).

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::PhysFrame;
use x86_64::PhysAddr;

/// PML4 slot ~128 (char4=4 in the VA's hex layout) -- distinct from
/// `ring3_probe`'s ~0x6000... (slot ~192) and `loader_probe`'s
/// DOMAIN_*_BASE at 0x7000... (slot ~224). Image base is intentionally
/// identical between the two domains created below: real `fork()`
/// mirrors the parent's VA layout into the child, and this probe exists
/// to prove that exact shape works, not a simplified same-domain case.
const IMAGE_BASE: u64 = 0x0000_4000_0000_0000;
const IMAGE_LEN: u64 = 0x1000;
const STACK_BASE: u64 = 0x0000_4000_0001_0000;
const STACK_LEN: u64 = 0x1000;
const IPC_BASE: u64 = 0x0000_4000_0002_0000;
const IPC_LEN: u64 = 0x1000;

const MARKER_BEFORE: u8 = 0xAA;
const MARKER_PARENT_AFTER: u8 = 0xBB;
const MARKER_CHILD_AFTER: u8 = 0xCC;

/// Runs the full share -> isolate -> resolve-with-copy -> resolve-in-
/// place round trip. `Ok(true)` means every check passed; `Ok(false)`
/// means the mechanism ran without erroring but produced the wrong
/// content somewhere (the interesting failure mode -- silent
/// corruption, not a crash); `Err` means a step failed outright.
///
/// # Safety
/// Must run after `k_vmm`'s PMM/paging state is initialized (true by
/// construction at this probe's boot-sequence position, alongside
/// `ring3_probe`/`loader_probe`) and before anything else uses the
/// `IMAGE_BASE`/`STACK_BASE`/`IPC_BASE` PML4 slot in the active root.
pub unsafe fn run() -> Result<bool, &'static str> {
    let parent_root = k_vmm::create_isolated_address_space(
        IMAGE_BASE, IMAGE_LEN, STACK_BASE, STACK_LEN, IPC_BASE, IPC_LEN,
    )
    .map_err(|_| "create parent domain failed")?;

    // Child: same VA layout as the parent, but image_len=0 so
    // create_isolated_address_space zeros that PML4 slot's image window
    // WITHOUT pre-populating it (map_anonymous_window no-ops on a zero
    // length) -- fork_cow_range below is what actually fills it in, the
    // same way a real module install's map_module_segments fills in an
    // image window create_isolated_address_space only reserved.
    let child_root = k_vmm::create_isolated_address_space(
        IMAGE_BASE, 0, STACK_BASE, STACK_LEN, IPC_BASE, IPC_LEN,
    )
    .map_err(|_| "create child domain failed")?;

    let (kernel_frame, kernel_flags) = Cr3::read_raw();
    let Ok(parent_frame) = PhysFrame::from_start_address(PhysAddr::new(parent_root)) else {
        return Err("parent root not frame-aligned");
    };
    let Ok(child_frame) = PhysFrame::from_start_address(PhysAddr::new(child_root)) else {
        return Err("child root not frame-aligned");
    };

    // Seed the parent's page with a known pattern, through its own
    // mapping (not a frame_to_ptr shortcut), before it's ever shared.
    Cr3::write_raw(parent_frame, kernel_flags);
    core::ptr::write_bytes(IMAGE_BASE as *mut u8, MARKER_BEFORE, IMAGE_LEN as usize);
    Cr3::write_raw(kernel_frame, kernel_flags);

    k_vmm::fork_cow_range(parent_root, child_root, IMAGE_BASE, IMAGE_LEN)
        .map_err(|_| "fork_cow_range failed")?;

    // Immediately after sharing, the child must see the parent's exact
    // pre-share content (same physical frame, read-only in both).
    Cr3::write_raw(child_frame, kernel_flags);
    let child_sees_before = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_BEFORE;
    Cr3::write_raw(kernel_frame, kernel_flags);
    if !child_sees_before {
        return Err("child did not see parent's pre-share content");
    }

    // Parent "faults": two sharers exist right now, so resolving must
    // take the copy path (not the in-place-promote path).
    let parent_resolved = k_vmm::resolve_cow_write_fault(parent_root, IMAGE_BASE)
        .map_err(|_| "resolve_cow_write_fault (parent) failed")?;
    if !parent_resolved {
        return Err("parent fault not recognized as CoW");
    }
    Cr3::write_raw(parent_frame, kernel_flags);
    core::ptr::write_bytes(IMAGE_BASE as *mut u8, MARKER_PARENT_AFTER, 1);
    let parent_wrote_ok = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_PARENT_AFTER;
    Cr3::write_raw(kernel_frame, kernel_flags);
    if !parent_wrote_ok {
        return Err("parent's write did not take effect after fault resolution");
    }

    // The entire point of CoW: the child's view must be completely
    // unaffected by the parent's write.
    Cr3::write_raw(child_frame, kernel_flags);
    let child_still_original = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_BEFORE;
    Cr3::write_raw(kernel_frame, kernel_flags);
    if !child_still_original {
        return Err("parent's write leaked into child's view");
    }

    // Child "faults" too: it's now the only remaining sharer of the
    // original frame, so resolving must take the in-place-promote path
    // (no allocation, no copy) instead of the copy path.
    let child_resolved = k_vmm::resolve_cow_write_fault(child_root, IMAGE_BASE)
        .map_err(|_| "resolve_cow_write_fault (child) failed")?;
    if !child_resolved {
        return Err("child fault not recognized as CoW");
    }
    Cr3::write_raw(child_frame, kernel_flags);
    core::ptr::write_bytes(IMAGE_BASE as *mut u8, MARKER_CHILD_AFTER, 1);
    let child_wrote_ok = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_CHILD_AFTER;
    Cr3::write_raw(kernel_frame, kernel_flags);
    if !child_wrote_ok {
        return Err("child's write did not take effect after fault resolution");
    }

    // Final cross-check: the parent's already-private copy must still
    // read back its own marker, unaffected by the child's later write.
    Cr3::write_raw(parent_frame, kernel_flags);
    let parent_final_ok = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_PARENT_AFTER;
    Cr3::write_raw(kernel_frame, kernel_flags);

    Ok(parent_final_ok)
}
