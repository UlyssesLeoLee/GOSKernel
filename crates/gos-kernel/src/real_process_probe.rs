//! ADR-019 §五 Phase 1 — one-shot proof that a synthetic ELF module
//! installed through the *real*, public `gos_supervisor::
//! install_loaded_module` + `bring_up_module` lifecycle actually reaches
//! `ModuleLifecycle::Running` -- not a standalone probe calling
//! `k_vmm`/`ring3_probe` directly the way `loader_probe.rs` does, and not
//! `ring3_enter_domain` called in isolation the way
//! `ring3_indirect_probe.rs` does. This is the thing Phase 1's whole
//! point was: does the ordinary module-install path a real caller (a
//! future `gpm install`, a shell command, ...) would use actually work
//! end to end, with every piece (`Privilege::User` gate, `map_module`'s
//! `Loaded`-format branch, the registered-function-pointer ring3
//! dispatch) reached the same way a real caller would reach them.
//!
//! Uses the exact same synthetic-ET_DYN technique `loader_probe.rs`
//! already proved reliable, with one real difference: `e_entry` is set
//! to the segment's own `p_vaddr` (0) rather than left unused, since
//! `install_loaded_module` reads it through `ParsedElf.entry_offset` --
//! `loader_probe.rs` never exercised that field at all (it hardcoded a
//! known VA and called `enter_ring3` directly). The shellcode issues the
//! production `SyscallNo::ModuleReturn` (0x08), not the boot probes' own
//! sentinel.

use gos_loader::elf::{PF_R, PF_X, PT_LOAD};

/// Minimal ET_DYN: header (64) + one PHDR (56) + 9 bytes of shellcode
/// (`mov eax, ModuleReturn; syscall; jmp $`), same shape as
/// `loader_probe::build_synthetic_module`.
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
    // e_entry = 0, matching the PT_LOAD segment's own p_vaddr below --
    // this is a virtual-address offset from image_base, not a file
    // offset, and install_loaded_module genuinely reads it (unlike
    // loader_probe's synthetic module, which left this field unused).
    elf[24..32].copy_from_slice(&0u64.to_le_bytes());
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

    // mov eax, ModuleReturn (0x08); syscall; jmp $ -- the production
    // completion signal, not ring3_probe's own sentinel.
    let s = SHELLCODE_OFF as usize;
    elf[s] = 0xB8;
    elf[s + 1..s + 5].copy_from_slice(&(crate::ring3::SyscallNo::ModuleReturn as u32).to_le_bytes());
    elf[s + 5] = 0x0F;
    elf[s + 6] = 0x05;
    elf[s + 7] = 0xEB;
    elf[s + 8] = 0xFE;

    elf
}

/// Runs `install_loaded_module` + `bring_up_module` on the synthetic
/// module and reports whether it reached `Running`.
///
/// # Safety
/// Must run after `gos_supervisor::register_ring3_entry` (main.rs does
/// this right after `ring3::init()`) and after `k_vmm`'s PMM/paging
/// state is initialized, alongside the other boot probes.
pub unsafe fn run() -> Result<bool, &'static str> {
    let elf = build_synthetic_module();
    let handle = match gos_supervisor::install_loaded_module(&elf) {
        Ok(h) => h,
        Err(e) => {
            crate::raw_serial_println(format_args!("real_process_probe: install_loaded_module failed: {:?}", e));
            return Err("install_loaded_module failed");
        }
    };
    if let Err(e) = gos_supervisor::bring_up_module(handle) {
        crate::raw_serial_println(format_args!("real_process_probe: bring_up_module failed: {:?}", e));
        return Err("bring_up_module failed");
    }
    let lifecycle = gos_supervisor::module_lifecycle(handle).map_err(|_| "module_lifecycle lookup failed")?;
    crate::raw_serial_println(format_args!("real_process_probe: lifecycle={:?}", lifecycle));
    Ok(lifecycle == gos_protocol::ModuleLifecycle::Running)
}
