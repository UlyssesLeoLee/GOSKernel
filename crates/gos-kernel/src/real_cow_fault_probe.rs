//! ADR-019 §五 Phase 1 step G — proof that a CoW-shared page resolves
//! through the REAL hardware `#PF` path (`k-idt::gos_trap_normalizer`'s
//! new `k_vmm::resolve_cow_write_fault` branch), not just through a
//! direct Rust call the way `cow_probe.rs` deliberately stuck to (see
//! that file's own doc comment on why it stopped short of this).
//!
//! Sets up the exact same parent/child CoW-sharing topology as
//! `cow_probe.rs`, but instead of calling `k_vmm::resolve_cow_write_fault`
//! directly, switches CR3 into the child domain and performs an ordinary
//! `write_bytes` against the shared page -- the CPU itself raises `#PF`
//! (the page is mapped read-only + `COW_MARKER`), which now runs through
//! the live IDT gate exactly like it would for a real forked process's
//! first write to its inherited memory. If the wiring is correct the
//! fault resolves transparently and the write instruction's own retry
//! (via `iretq` back to the same faulting `RIP`) just succeeds -- from
//! this function's point of view the store looks like it always does.
//! If the wiring is wrong, the likely failure modes are a hang (fault
//! keeps re-firing without resolving) or a corrupted/absent write (the
//! branch was reached but did the wrong thing) -- both are checked for.

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::PhysFrame;
use x86_64::PhysAddr;

/// PML4 slot ~64 (0x2000...) -- distinct from every other boot probe's
/// domain range (cow_probe: 0x4000/~128, ring3_probe/loader_probe's
/// CODE_VADDR: 0x6000/~192, loader_probe's DOMAIN_*_BASE: 0x7000/~224,
/// ring3_indirect_probe: 0x3000/~96, ring3_multidomain_probe: 0x5000/~160).
/// Must stay in the 0x0000_0xxx..0x0000_7xxx range -- canonical low-half
/// addresses require bits 63:47 all-zero, so the top nibble here can only
/// be 0x0-0x7 (0x8 and up sets bit 47 while leaving 48-63 clear, which is
/// non-canonical and #GPs on the first real dereference).
const IMAGE_BASE: u64 = 0x0000_2000_0000_0000;
const IMAGE_LEN: u64 = 0x1000;
const STACK_BASE: u64 = 0x0000_2000_0001_0000;
const STACK_LEN: u64 = 0x1000;
const IPC_BASE: u64 = 0x0000_2000_0002_0000;
const IPC_LEN: u64 = 0x1000;

const MARKER_BEFORE: u8 = 0xDD;
const MARKER_CHILD_AFTER: u8 = 0xEE;

/// # Safety
/// Must run after both `k_vmm`'s PMM/paging state AND `k-idt`'s IDT are
/// initialized (the whole point is exercising the live `#PF` gate), and
/// before anything else uses this probe's PML4 slot in the active root.
pub unsafe fn run() -> Result<bool, &'static str> {
    let parent_root = k_vmm::create_isolated_address_space(
        IMAGE_BASE, IMAGE_LEN, STACK_BASE, STACK_LEN, IPC_BASE, IPC_LEN,
    )
    .map_err(|_| "create parent domain failed")?;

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

    Cr3::write_raw(parent_frame, kernel_flags);
    core::ptr::write_bytes(IMAGE_BASE as *mut u8, MARKER_BEFORE, IMAGE_LEN as usize);
    Cr3::write_raw(kernel_frame, kernel_flags);

    k_vmm::fork_cow_range(parent_root, child_root, IMAGE_BASE, IMAGE_LEN)
        .map_err(|_| "fork_cow_range failed")?;

    // The real test: switch into the child and just write. If the #PF
    // this raises isn't resolved and retried correctly, this line either
    // hangs (fault loop) or the kernel resets (unhandled fault / triple
    // fault) -- either way, the probe never reaches the code below.
    Cr3::write_raw(child_frame, kernel_flags);
    core::ptr::write_bytes(IMAGE_BASE as *mut u8, MARKER_CHILD_AFTER, 1);
    let child_wrote_ok = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_CHILD_AFTER;
    Cr3::write_raw(kernel_frame, kernel_flags);
    if !child_wrote_ok {
        return Err("child's real-#PF write did not take effect");
    }

    // CoW's entire point: the parent's independent frame must be
    // unaffected by a fault that was resolved via copy-on-write in the
    // child (this only takes the copy path, not in-place-promote, since
    // the parent is still a live sharer of the original frame).
    Cr3::write_raw(parent_frame, kernel_flags);
    let parent_unaffected = core::ptr::read(IMAGE_BASE as *const u8) == MARKER_BEFORE;
    Cr3::write_raw(kernel_frame, kernel_flags);

    Ok(parent_unaffected)
}
