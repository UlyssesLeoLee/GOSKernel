//! Into ring 3 and back.
//!
//! [`run`] loads a program's registers and page tables and returns when it makes
//! a system call, causes a fault or is interrupted.  While it runs, [`ACTIVE`]
//! points to its registers; the system-call entry and the trap handler look
//! there first, store what the program had and jump back into [`run`].

use core::arch::naked_asm;
use core::mem::offset_of;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use gos_compat::{Regs, Trap, TOP};
use x86_64::registers::control::{Cr4, Cr4Flags};
use x86_64::registers::model_specific::Msr;

use crate::PageSpace;

/// The running program's [`Regs`], or 0.
static ACTIVE: AtomicU64 = AtomicU64::new(0);
/// The kernel's stack while a program runs.
static KERNEL_STACK: AtomicU64 = AtomicU64::new(0);
/// The program's stack while its registers are being stored.
static SPARE: AtomicU64 = AtomicU64::new(0);
/// Why it stopped: vector, error code, address.
static WHY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Programs may use AVX.
static AVX: AtomicBool = AtomicBool::new(false);

const SYSCALL: u64 = 0x100;
const FS_BASE: u32 = 0xC000_0100;
const GS_BASE: u32 = 0xC000_0101;

const PAGE_FAULT: u64 = 14;
const FIRST_IRQ: u64 = 32;

const FLAGS: u64 = 0x202;
/// Flags a program may bring along.
const OWN_FLAGS: u64 = 0x24_0CD5;
const MXCSR: usize = 24;

/// Call once, after the interrupt table is up.
pub fn init() {
    // Registers that `run` does not store must stay out of reach, and so must
    // instructions that change the segment bases unseen.
    // SAFETY: the kernel uses none of these, and XCR0 gets only parts that the
    // CPU has.
    unsafe {
        const XSAVE_AND_AVX: u32 = 1 << 26 | 1 << 28;
        let avx = core::arch::x86_64::__cpuid(1).ecx & XSAVE_AND_AVX == XSAVE_AND_AVX;
        let mut cr4 = Cr4::read();
        cr4.remove(Cr4Flags::FSGSBASE);
        cr4.set(Cr4Flags::OSXSAVE, avx);
        Cr4::write(cr4);
        if avx {
            // x87, SSE and AVX; not AVX-512.
            core::arch::asm!("xsetbv", in("ecx") 0, in("eax") 7, in("edx") 0, options(nostack, preserves_flags));
        }
        AVX.store(avx, Relaxed);
    }
    k_idt::set_user_trap(trapped);
}

/// Run a program until something stops it.
pub fn run(regs: &mut Regs, space: &PageSpace) -> Trap {
    if regs.rip >= TOP {
        // `iretq` itself would fault, inside the kernel.
        return Trap::Fault { vector: PAGE_FAULT as u8, error: 0x14, address: regs.rip };
    }
    regs.rflags = regs.rflags & OWN_FLAGS | FLAGS;
    regs.fx[MXCSR + 2..MXCSR + 4].fill(0);
    let selectors = &k_gdt::gdt_state().selectors;
    let (code, data) = (u64::from(selectors.user_code_selector.0), u64::from(selectors.user_data_selector.0));
    let base = |v: u64| if v < 1 << 47 { v } else { 0 };
    // SAFETY: the bases are canonical and the kernel has no use for them; `space`
    // maps the kernel like the current tables, and `regs` is sanitised.
    unsafe {
        core::arch::asm!("mov fs, {0:x}", "mov gs, {0:x}", in(reg) 0, options(nostack, preserves_flags));
        Msr::new(FS_BASE).write(base(regs.fs));
        Msr::new(GS_BASE).write(base(regs.gs));
        // The kernel has no AVX code, so the upper halves stay as they are from
        // here to the program and back, whatever interrupts do.
        let avx = AVX.load(Relaxed);
        if avx {
            load_upper(&regs.ymm);
        }
        enter(regs, space.root(), code, data);
        if avx {
            store_upper(&mut regs.ymm);
        }
    }
    let [vector, error, address] = [0, 1, 2].map(|i| WHY[i].load(Relaxed));
    match vector {
        SYSCALL => Trap::Syscall,
        FIRST_IRQ.. => Trap::Interrupt,
        // Caused by a device, not by the program.
        11 | 13 if error & 1 != 0 => Trap::Interrupt,
        _ => Trap::Fault { vector: vector as u8, error, address },
    }
}

/// # Safety
/// AVX must be enabled.
unsafe fn load_upper(from: &[u8; 256]) {
    // SAFETY: reads 256 bytes; the lower halves, which the compiler knows, stay.
    unsafe {
        core::arch::asm!(
            "vinsertf128 ymm0, ymm0, [{0} + 0], 1",
            "vinsertf128 ymm1, ymm1, [{0} + 16], 1",
            "vinsertf128 ymm2, ymm2, [{0} + 32], 1",
            "vinsertf128 ymm3, ymm3, [{0} + 48], 1",
            "vinsertf128 ymm4, ymm4, [{0} + 64], 1",
            "vinsertf128 ymm5, ymm5, [{0} + 80], 1",
            "vinsertf128 ymm6, ymm6, [{0} + 96], 1",
            "vinsertf128 ymm7, ymm7, [{0} + 112], 1",
            "vinsertf128 ymm8, ymm8, [{0} + 128], 1",
            "vinsertf128 ymm9, ymm9, [{0} + 144], 1",
            "vinsertf128 ymm10, ymm10, [{0} + 160], 1",
            "vinsertf128 ymm11, ymm11, [{0} + 176], 1",
            "vinsertf128 ymm12, ymm12, [{0} + 192], 1",
            "vinsertf128 ymm13, ymm13, [{0} + 208], 1",
            "vinsertf128 ymm14, ymm14, [{0} + 224], 1",
            "vinsertf128 ymm15, ymm15, [{0} + 240], 1",
            in(reg) from.as_ptr(), options(nostack, readonly, preserves_flags),
        );
    }
}

/// Leaves nothing behind in the registers.
///
/// # Safety
/// AVX must be enabled.
unsafe fn store_upper(to: &mut [u8; 256]) {
    // SAFETY: writes 256 bytes; the lower halves stay.
    unsafe {
        core::arch::asm!(
            "vextractf128 [{0} + 0], ymm0, 1",
            "vextractf128 [{0} + 16], ymm1, 1",
            "vextractf128 [{0} + 32], ymm2, 1",
            "vextractf128 [{0} + 48], ymm3, 1",
            "vextractf128 [{0} + 64], ymm4, 1",
            "vextractf128 [{0} + 80], ymm5, 1",
            "vextractf128 [{0} + 96], ymm6, 1",
            "vextractf128 [{0} + 112], ymm7, 1",
            "vextractf128 [{0} + 128], ymm8, 1",
            "vextractf128 [{0} + 144], ymm9, 1",
            "vextractf128 [{0} + 160], ymm10, 1",
            "vextractf128 [{0} + 176], ymm11, 1",
            "vextractf128 [{0} + 192], ymm12, 1",
            "vextractf128 [{0} + 208], ymm13, 1",
            "vextractf128 [{0} + 224], ymm14, 1",
            "vextractf128 [{0} + 240], ymm15, 1",
            "vzeroupper",
            in(reg) to.as_mut_ptr(), options(nostack, preserves_flags),
        );
    }
}

/// # Safety
/// `regs` must be fit to run in ring 3, `root` must map the kernel.
#[unsafe(naked)]
unsafe extern "C" fn enter(regs: *mut Regs, root: u64, code: u64, data: u64) {
    naked_asm!(
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "pushfq",
        "mov rax, cr3",
        "push rax",
        "cli",
        "mov [rip + {stack}], rsp",
        "mov [rip + {active}], rdi",
        "mov cr3, rsi",
        "fxrstor64 [rdi + {fx}]",
        "push rcx",
        "push [rdi + {rsp}]",
        "push [rdi + {rflags}]",
        "push rdx",
        "push [rdi + {rip}]",
        "mov rax, [rdi + {rax}]",
        "mov rcx, [rdi + {rcx}]",
        "mov rdx, [rdi + {rdx}]",
        "mov rbx, [rdi + {rbx}]",
        "mov rbp, [rdi + {rbp}]",
        "mov rsi, [rdi + {rsi}]",
        "mov r8, [rdi + {r8}]",
        "mov r9, [rdi + {r9}]",
        "mov r10, [rdi + {r10}]",
        "mov r11, [rdi + {r11}]",
        "mov r12, [rdi + {r12}]",
        "mov r13, [rdi + {r13}]",
        "mov r14, [rdi + {r14}]",
        "mov r15, [rdi + {r15}]",
        "mov rdi, [rdi + {rdi}]",
        "iretq",
        stack = sym KERNEL_STACK,
        active = sym ACTIVE,
        fx = const offset_of!(Regs, fx),
        rsp = const offset_of!(Regs, rsp),
        rflags = const offset_of!(Regs, rflags),
        rip = const offset_of!(Regs, rip),
        rax = const offset_of!(Regs, rax),
        rcx = const offset_of!(Regs, rcx),
        rdx = const offset_of!(Regs, rdx),
        rbx = const offset_of!(Regs, rbx),
        rbp = const offset_of!(Regs, rbp),
        rsi = const offset_of!(Regs, rsi),
        rdi = const offset_of!(Regs, rdi),
        r8 = const offset_of!(Regs, r8),
        r9 = const offset_of!(Regs, r9),
        r10 = const offset_of!(Regs, r10),
        r11 = const offset_of!(Regs, r11),
        r12 = const offset_of!(Regs, r12),
        r13 = const offset_of!(Regs, r13),
        r14 = const offset_of!(Regs, r14),
        r15 = const offset_of!(Regs, r15),
    )
}

/// Return from [`enter`], from wherever the CPU is.
#[unsafe(naked)]
extern "C" fn leave() -> ! {
    naked_asm!(
        "mov rsp, [rip + {stack}]",
        "mov qword ptr [rip + {active}], 0",
        "pop rax",
        "mov cr3, rax",
        "cld",
        "fninit",
        "push 0x1F80",
        "ldmxcsr [rsp]",
        "add rsp, 8",
        "popfq",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "pop rbx",
        "ret",
        stack = sym KERNEL_STACK,
        active = sym ACTIVE,
    )
}


/// Where `syscall` leads.  Anything but one of our programs goes on to the
/// kernel's own entry, `gos_module_syscall_entry`, untouched.
#[unsafe(naked)]
pub extern "C" fn syscall_entry() {
    naked_asm!(
        "cmp qword ptr [rip + {active}], 0",
        "je gos_module_syscall_entry",
        // Interrupts are off and the stack is still the program's.
        "mov [rip + {spare}], rsp",
        "mov rsp, [rip + {active}]",
        "mov [rsp + {rax}], rax",
        "mov [rsp + {rcx}], rcx",
        "mov [rsp + {rip}], rcx",
        "mov [rsp + {r11}], r11",
        "mov [rsp + {rflags}], r11",
        "mov [rsp + {rdx}], rdx",
        "mov [rsp + {rbx}], rbx",
        "mov [rsp + {rbp}], rbp",
        "mov [rsp + {rsi}], rsi",
        "mov [rsp + {rdi}], rdi",
        "mov [rsp + {r8}], r8",
        "mov [rsp + {r9}], r9",
        "mov [rsp + {r10}], r10",
        "mov [rsp + {r12}], r12",
        "mov [rsp + {r13}], r13",
        "mov [rsp + {r14}], r14",
        "mov [rsp + {r15}], r15",
        "mov rax, [rip + {spare}]",
        "mov [rsp + {rsp}], rax",
        "fxsave64 [rsp + {fx}]",
        "mov qword ptr [rip + {why}], {syscall}",
        "jmp {leave}",
        active = sym ACTIVE,
        spare = sym SPARE,
        why = sym WHY,
        syscall = const SYSCALL,
        leave = sym leave,
        fx = const offset_of!(Regs, fx),
        rsp = const offset_of!(Regs, rsp),
        rflags = const offset_of!(Regs, rflags),
        rip = const offset_of!(Regs, rip),
        rax = const offset_of!(Regs, rax),
        rcx = const offset_of!(Regs, rcx),
        rdx = const offset_of!(Regs, rdx),
        rbx = const offset_of!(Regs, rbx),
        rbp = const offset_of!(Regs, rbp),
        rsi = const offset_of!(Regs, rsi),
        rdi = const offset_of!(Regs, rdi),
        r8 = const offset_of!(Regs, r8),
        r9 = const offset_of!(Regs, r9),
        r10 = const offset_of!(Regs, r10),
        r11 = const offset_of!(Regs, r11),
        r12 = const offset_of!(Regs, r12),
        r13 = const offset_of!(Regs, r13),
        r14 = const offset_of!(Regs, r14),
        r15 = const offset_of!(Regs, r15),
    )
}

/// The trap handler's hook for interrupts and faults from ring 3.  Returns only
/// if no program of ours was running.
fn trapped(raw: &k_idt::RawStack, fx: &[u8; 512]) {
    let regs = ACTIVE.load(Relaxed) as *mut Regs;
    if regs.is_null() {
        return;
    }
    let address: u64;
    // SAFETY: `run` holds these registers exclusively borrowed and does not touch
    // them until `leave` has returned to it.  Interrupts are off.
    unsafe {
        core::arch::asm!("mov {}, cr2", out(reg) address, options(nomem, nostack, preserves_flags));
        let r = &mut *regs;
        [r.rax, r.rcx, r.rdx, r.rbx, r.rbp, r.rsi, r.rdi] = [raw.rax, raw.rcx, raw.rdx, raw.rbx, raw.rbp, raw.rsi, raw.rdi];
        [r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15] = [raw.r8, raw.r9, raw.r10, raw.r11, raw.r12, raw.r13, raw.r14, raw.r15];
        [r.rip, r.rsp, r.rflags] = [raw.rip, raw.rsp, raw.rflags];
        r.fx = *fx;
    }
    for (slot, v) in WHY.iter().zip([raw.vector, raw.error_code, address]) {
        slot.store(v, Relaxed);
    }
    leave()
}
