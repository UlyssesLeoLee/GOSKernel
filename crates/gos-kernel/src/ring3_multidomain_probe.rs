//! ADR-019 §五-5 diagnostic follow-up — single-variable test isolating
//! "a *new* isolated domain" from "a *new* crate" as the cause of the
//! reverted `exec` attempt's unresolved boot hang (see the ADR's own
//! §五 item 5 text, suggestion (b): "先在 gos-kernel 里做，不急着挪到
//! gos-supervisor，搞清楚"新 crate + 新 domain"组合能不能工作后再决定
//! 要不要复制").
//!
//! That attempt combined two changes at once: (1) a fresh copy of
//! `enter_ring3`'s asm shape living in a *different* crate
//! (`gos-supervisor`, which cannot depend on `gos-kernel`), and (2) a
//! domain that wasn't the first one created this boot. It hung before
//! `iretq` with no confirmed root cause, and was fully reverted rather
//! than left broken. This probe reruns variable (2) alone: the
//! *unmodified*, already-proven `ring3_probe::enter_ring3` (no new
//! crate, no duplicated asm), inside a domain created *after*
//! `loader_probe`'s and `cow_probe`'s domains already exist this boot
//! (this is domain #4 by the time it runs, not domain #1).
//!
//! If this passes, domain multiplicity is cleared as a suspect entirely
//! -- the next real attempt at the production mechanism should focus on
//! what's different about the cross-crate asm duplication itself (byte-
//! for-byte diff against `ring3_probe.rs`, its own separate
//! `KERNEL_RESUME_RSP`-equivalent static, codegen flags for that crate)
//! rather than anything about "which domain number" it runs in.

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{PageTableFlags, PhysFrame};
use x86_64::PhysAddr;

/// PML4 slot ~160 (char4=5) -- distinct from `ring3_probe`'s own
/// mapping (~192), `loader_probe`'s domain (~224), and `cow_probe`'s
/// domain (~128, char4=4).
const CODE_VADDR: u64 = 0x0000_5000_0000_0000;
const STACK_VADDR: u64 = 0x0000_5000_0000_1000;
const STACK_TOP: u64 = STACK_VADDR + 0x1000;

const DOMAIN_IMAGE_BASE: u64 = 0x0000_5000_0001_0000;
const DOMAIN_IMAGE_LEN: u64 = 0x1000;
const DOMAIN_STACK_BASE: u64 = 0x0000_5000_0002_0000;
const DOMAIN_STACK_LEN: u64 = 0x1000;
const DOMAIN_IPC_BASE: u64 = 0x0000_5000_0003_0000;
const DOMAIN_IPC_LEN: u64 = 0x1000;

/// Returns `Ok(true)` iff the sentinel syscall fired from inside this
/// (not-the-first) domain -- i.e. the unmodified trampoline mechanism
/// works regardless of how many other domains already exist this boot.
///
/// # Safety
/// Same preconditions as `ring3_probe::run`/`loader_probe::run`; must
/// run after both of those (and, in this tree, after `cow_probe::run`)
/// so this is genuinely not the first domain-based excursion.
pub unsafe fn run() -> Result<bool, &'static str> {
    let domain_root = k_vmm::create_isolated_address_space(
        DOMAIN_IMAGE_BASE,
        DOMAIN_IMAGE_LEN,
        DOMAIN_STACK_BASE,
        DOMAIN_STACK_LEN,
        DOMAIN_IPC_BASE,
        DOMAIN_IPC_LEN,
    )
    .map_err(|_| "create_isolated_address_space failed")?;

    // Code/stack pages: this probe's own choice of address, exactly
    // like ring3_probe/loader_probe do for theirs -- not the domain's
    // reserved image/stack/ipc windows.
    k_vmm::map_anonymous_window(
        domain_root,
        CODE_VADDR,
        0x1000,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE,
    )
    .map_err(|_| "map code page failed")?;
    k_vmm::map_anonymous_window(
        domain_root,
        STACK_VADDR,
        0x1000,
        PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::USER_ACCESSIBLE
            | PageTableFlags::NO_EXECUTE,
    )
    .map_err(|_| "map stack page failed")?;

    // Identical shellcode to ring3_probe/loader_probe: mov eax, SENTINEL;
    // syscall; jmp $. Written through the domain's own mapping while the
    // kernel's own CR3 is still active -- map_anonymous_window mapped
    // this into `domain_root`'s tables, not the active ones, so this
    // write must happen after switching CR3 into the domain.
    let (kernel_frame, kernel_flags) = Cr3::read_raw();
    let Ok(domain_frame) = PhysFrame::from_start_address(PhysAddr::new(domain_root)) else {
        return Err("domain root not frame-aligned");
    };

    Cr3::write_raw(domain_frame, kernel_flags);
    let code = CODE_VADDR as *mut u8;
    core::ptr::write(code, 0xB8);
    core::ptr::write_unaligned(
        code.add(1) as *mut u32,
        crate::ring3_probe::SENTINEL_SYSCALL as u32,
    );
    core::ptr::write(code.add(5), 0x0F);
    core::ptr::write(code.add(6), 0x05);
    core::ptr::write(code.add(7), 0xEB);
    core::ptr::write(code.add(8), 0xFE);

    // Reset FIRED -- see enter_ring3's own doc comment on why a stale
    // `true` from an earlier excursion this boot (ring3_probe's own,
    // loader_probe's) would otherwise be misread as this one succeeding.
    crate::ring3_probe::FIRED.store(false, core::sync::atomic::Ordering::SeqCst);

    let selectors = &k_gdt::gdt_state().selectors;
    crate::ring3_probe::enter_ring3(
        CODE_VADDR,
        STACK_TOP,
        selectors.user_code_selector.0 as u64,
        selectors.user_data_selector.0 as u64,
    );
    // enter_ring3 only returns after the sentinel syscall is caught and
    // return_to_kernel longjmps back -- CR3 is still the domain's root
    // here (the longjmp restores registers/RSP, not CR3).
    Cr3::write_raw(kernel_frame, kernel_flags);

    Ok(crate::ring3_probe::FIRED.load(core::sync::atomic::Ordering::SeqCst))
}
