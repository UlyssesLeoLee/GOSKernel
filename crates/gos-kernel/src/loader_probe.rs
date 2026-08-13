//! ADR-019 §五-4 — one-shot proof that a module loaded through the real
//! `gos_loader::gosmod::load_etdyn` + `k_vmm::map_module_segments`
//! pipeline (not hand-poked shellcode) actually executes in ring3
//! *inside an isolated domain's own page table*, not the kernel's.
//!
//! Builds a minimal synthetic ET_DYN in a byte buffer at boot time (one
//! PT_LOAD segment, R+X, containing the same sentinel-syscall shellcode
//! `ring3_probe` already proved the trampoline catches -- this probe
//! isn't re-proving the trampoline, it's proving the loader+mapper path
//! that feeds it a real module instead of a hand-built page), runs it
//! through the loader pipeline, creates a fresh isolated domain via
//! `k_vmm::create_isolated_address_space`, maps the loaded segments into
//! it with `k_vmm::map_module_segments` (per-segment R/W/X + the
//! USER_ACCESSIBLE bit that domain windows don't set today), switches
//! CR3 into the domain, and reuses `ring3_probe::enter_ring3` for the
//! actual CPL0->CPL3->CPL0 round trip -- no new naked asm, that
//! mechanism is already proven; the only new thing this probe adds is
//! *which* CR3 is active during the excursion and *how* the executable
//! bytes got there.
//!
//! Deliberately does NOT use the domain's own reserved image/stack/ipc
//! windows (`create_isolated_address_space`'s own mapping of those three
//! is unrelated to this probe and untouched) -- this probe maps its own
//! code/stack pages at addresses it picks itself, exactly like
//! `ring3_probe` does in the kernel's own address space, just now inside
//! a *different* page table. Whether the domain's own image window
//! should itself become segment-aware is a separate, later decision
//! (ADR-019 §五 item 5, exec) once there's a real module-install call
//! site that needs it.

use gos_loader::elf::{PF_R, PF_X, PT_LOAD};
use gos_loader::gosmod::load_etdyn;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{PageTableFlags, PhysFrame};
use x86_64::PhysAddr;

/// Distinct from `ring3_probe`'s own PROBE_CODE_VADDR/PROBE_STACK_VADDR
/// -- doesn't need to be (different page table entirely), kept distinct
/// anyway so a serial-log dump of either probe's addresses is
/// unambiguous about which probe produced it.
const CODE_VADDR: u64 = 0x0000_6000_0002_0000;
const STACK_VADDR: u64 = 0x0000_6000_0003_0000;
const STACK_TOP: u64 = STACK_VADDR + 0x1000;

const DOMAIN_IMAGE_BASE: u64 = 0x0000_7000_0000_0000;
const DOMAIN_IMAGE_LEN: u64 = 0x1000;
const DOMAIN_STACK_BASE: u64 = 0x0000_7000_0001_0000;
const DOMAIN_STACK_LEN: u64 = 0x1000;
const DOMAIN_IPC_BASE: u64 = 0x0000_7000_0002_0000;
const DOMAIN_IPC_LEN: u64 = 0x1000;

/// Build a minimal ET_DYN: header + one PHDR (PT_LOAD, R+X, vaddr=0) +
/// the same 9-byte sentinel-syscall shellcode `ring3_probe` writes by
/// hand. No PT_DYNAMIC -- this probe's entry point is simply segment 0's
/// `virt_addr` (known by construction), not resolved via `.dynsym`;
/// symbol resolution is already covered by
/// `gosmod_load_etdyn_pipelines_relocs_and_symbols` (host-tested) and
/// isn't what this live-boot probe exists to re-prove.
fn build_synthetic_module() -> [u8; 64 + 56 + 9] {
    const SHELLCODE_OFF: u64 = 64 + 56;
    let mut elf = [0u8; 64 + 56 + 9];
    elf[..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    elf[4] = 2; // ELFCLASS64
    elf[5] = 1; // ELFDATA2LSB
    elf[6] = 1; // EI_VERSION
    elf[7] = 0; // EI_OSABI = SYSV
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    elf[24..32].copy_from_slice(&0u64.to_le_bytes()); // e_entry (unused, no dynsym)
    elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum

    let p0 = 64usize;
    elf[p0..p0 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
    elf[p0 + 4..p0 + 8].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
    elf[p0 + 8..p0 + 16].copy_from_slice(&SHELLCODE_OFF.to_le_bytes()); // p_offset
    elf[p0 + 16..p0 + 24].copy_from_slice(&0u64.to_le_bytes()); // p_vaddr = 0
    elf[p0 + 24..p0 + 32].copy_from_slice(&0u64.to_le_bytes()); // p_paddr
    elf[p0 + 32..p0 + 40].copy_from_slice(&9u64.to_le_bytes()); // p_filesz
    elf[p0 + 40..p0 + 48].copy_from_slice(&9u64.to_le_bytes()); // p_memsz

    // Same shellcode ring3_probe.rs writes by hand: mov eax, SENTINEL;
    // syscall; jmp $.
    let s = SHELLCODE_OFF as usize;
    elf[s] = 0xB8;
    elf[s + 1..s + 5].copy_from_slice(&(crate::ring3_probe::SENTINEL_SYSCALL as u32).to_le_bytes());
    elf[s + 5] = 0x0F;
    elf[s + 6] = 0x05;
    elf[s + 7] = 0xEB;
    elf[s + 8] = 0xFE;

    elf
}

/// Run the full loader-to-ring3 pipeline once and report whether the
/// sentinel syscall fired from inside the isolated domain. Returns
/// `Err` with a short reason string if any step before the ring3
/// excursion itself failed (loader/mapper/domain-creation errors are
/// distinguished from "the excursion ran but didn't catch the syscall"
/// so a boot log can tell those apart).
///
/// # Safety
/// Same preconditions as `ring3_probe::run` (after `k_gdt::boot_init_gdt`
/// and `ring3::init`), plus: must run after `k_vmm`'s own PMM/paging
/// state is initialized (true by construction -- `ring3_probe::run`
/// already exercises `k_vmm::map_anonymous_window` earlier in boot).
pub unsafe fn run() -> Result<bool, &'static str> {
    let elf = build_synthetic_module();
    let mut image = [0u8; 9];
    let loaded = load_etdyn(&elf, &mut image, CODE_VADDR).map_err(|_| "load_etdyn failed")?;
    if loaded.segment_count == 0 {
        return Err("no PT_LOAD segments surfaced");
    }

    let domain_root = k_vmm::create_isolated_address_space(
        DOMAIN_IMAGE_BASE,
        DOMAIN_IMAGE_LEN,
        DOMAIN_STACK_BASE,
        DOMAIN_STACK_LEN,
        DOMAIN_IPC_BASE,
        DOMAIN_IPC_LEN,
    )
    .map_err(|_| "create_isolated_address_space failed")?;

    k_vmm::map_module_segments(domain_root, CODE_VADDR, &image, loaded.segments())
        .map_err(|_| "map_module_segments failed")?;

    // Stack page: this probe's own choice of address (not the domain's
    // reserved stack window, which create_isolated_address_space already
    // mapped without USER_ACCESSIBLE -- mapping the same pages again here
    // would just fail as already-mapped). PRESENT | WRITABLE |
    // USER_ACCESSIBLE | NO_EXECUTE, matching ring3_probe's own stack page
    // exactly.
    k_vmm::map_anonymous_window(
        domain_root,
        STACK_VADDR,
        0x1000,
        PageTableFlags::PRESENT
            | PageTableFlags::WRITABLE
            | PageTableFlags::USER_ACCESSIBLE
            | PageTableFlags::NO_EXECUTE,
    )
    .map_err(|_| "map domain stack page failed")?;

    // Reset FIRED before this excursion -- see enter_ring3's own doc
    // comment on why a stale `true` from ring3_probe::run's earlier,
    // separate excursion would otherwise be misread as this one having
    // succeeded.
    crate::ring3_probe::FIRED.store(false, core::sync::atomic::Ordering::SeqCst);

    let (kernel_frame, kernel_flags) = Cr3::read_raw();
    let Ok(domain_frame) = PhysFrame::from_start_address(PhysAddr::new(domain_root)) else {
        return Err("domain root not frame-aligned");
    };

    let selectors = &k_gdt::gdt_state().selectors;
    Cr3::write_raw(domain_frame, kernel_flags);
    crate::ring3_probe::enter_ring3(
        CODE_VADDR,
        STACK_TOP,
        selectors.user_code_selector.0 as u64,
        selectors.user_data_selector.0 as u64,
    );
    // enter_ring3 only returns once the sentinel syscall has been caught
    // and return_to_kernel has longjmp'd back -- CR3 is still the
    // domain's root at this point (the longjmp restores registers/RSP,
    // not CR3), so restore it explicitly before doing anything else that
    // assumes the kernel's own mappings (which, per create_isolated_
    // address_space's full-PML4-clone, were ALSO valid the whole time --
    // this restore is about returning to a well-defined, unsurprising
    // state afterward, not about correctness of what already ran).
    Cr3::write_raw(kernel_frame, kernel_flags);

    Ok(crate::ring3_probe::FIRED.load(core::sync::atomic::Ordering::SeqCst))
}
