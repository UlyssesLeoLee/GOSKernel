//! ADR-019 §五-5 — one-shot proof of the *production* ring3-entry
//! mechanism: `gos_supervisor::ring3_enter_domain` calling through a
//! registered function pointer into the kernel's unmodified
//! `ring3_probe::enter_ring3` (no duplicated asm anywhere), and the real
//! `SyscallNo::ModuleReturn` syscall (not the boot probe's own sentinel)
//! completing the round trip via `ring3_probe::on_module_return`.
//!
//! This is deliberately narrower than a full `install_module`/
//! `start_module` run: `start_module`'s `Privilege::User` gate is still
//! closed (see `gos-supervisor/src/lib.rs`'s own comment on it), so
//! nothing can reach `Supervisor::enter_loaded_module` through the real
//! module lifecycle yet -- opening that gate is a separate, later
//! decision once this mechanism itself has been reviewed, same
//! discipline `cow_probe`/`ring3_multidomain_probe` already followed for
//! their own pieces. This probe calls `gos_supervisor::ring3_enter_domain`
//! directly instead, exercising exactly the new mechanism (registration +
//! indirection + the new syscall number) without also depending on that
//! separate decision.

use x86_64::structures::paging::PageTableFlags;

/// PML4 slot ~96 (char4=3) -- distinct from every other probe's domain
/// this boot (`ring3_multidomain_probe` ~160, `cow_probe` ~128,
/// `loader_probe` ~224, `ring3_probe`'s own kernel-CR3 mapping ~192).
const CODE_VADDR: u64 = 0x0000_3000_0000_0000;
const STACK_VADDR: u64 = 0x0000_3000_0000_1000;
const STACK_TOP: u64 = STACK_VADDR + 0x1000;

const DOMAIN_IMAGE_BASE: u64 = 0x0000_3000_0001_0000;
const DOMAIN_IMAGE_LEN: u64 = 0x1000;
const DOMAIN_STACK_BASE: u64 = 0x0000_3000_0002_0000;
const DOMAIN_STACK_LEN: u64 = 0x1000;
const DOMAIN_IPC_BASE: u64 = 0x0000_3000_0003_0000;
const DOMAIN_IPC_LEN: u64 = 0x1000;

/// Returns `Ok(true)` iff `SyscallNo::ModuleReturn` fired from inside
/// the domain, proving the registered-function-pointer indirection and
/// the new syscall number both work end to end.
///
/// # Safety
/// Must run after `gos_supervisor::register_ring3_entry` has been
/// called (main.rs does this right after `ring3::init()`) and after
/// `k_vmm`'s PMM/paging state is initialized, alongside the other boot
/// probes.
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

    // Write the shellcode through the domain's own mapping -- switch CR3
    // first, exactly like cow_probe does for its content writes.
    use x86_64::registers::control::Cr3;
    use x86_64::structures::paging::PhysFrame;
    use x86_64::PhysAddr;
    let (kernel_frame, kernel_flags) = Cr3::read_raw();
    let Ok(domain_frame) = PhysFrame::from_start_address(PhysAddr::new(domain_root)) else {
        return Err("domain root not frame-aligned");
    };
    Cr3::write_raw(domain_frame, kernel_flags);
    // mov eax, ModuleReturn (0x08); syscall; jmp $ -- same shape as
    // ring3_probe's own sentinel shellcode, different syscall number.
    let code = CODE_VADDR as *mut u8;
    core::ptr::write(code, 0xB8);
    core::ptr::write_unaligned(code.add(1) as *mut u32, crate::ring3::SyscallNo::ModuleReturn as u32);
    core::ptr::write(code.add(5), 0x0F);
    core::ptr::write(code.add(6), 0x05);
    core::ptr::write(code.add(7), 0xEB);
    core::ptr::write(code.add(8), 0xFE);
    Cr3::write_raw(kernel_frame, kernel_flags);

    crate::ring3_probe::MODULE_RETURN_FIRED.store(false, core::sync::atomic::Ordering::SeqCst);

    // The whole point: this goes through gos_supervisor's public API,
    // not a raw enter_ring3 call from this crate -- if the previous
    // duplicated-asm attempt's hang were somehow about *anything* other
    // than the duplication itself, calling through the real production
    // entry point (registration + indirection) is what would surface it.
    gos_supervisor::ring3_enter_domain(domain_root, CODE_VADDR, STACK_TOP)
        .map_err(|_| "ring3_enter_domain failed")?;

    Ok(crate::ring3_probe::MODULE_RETURN_FIRED.load(core::sync::atomic::Ordering::SeqCst))
}
