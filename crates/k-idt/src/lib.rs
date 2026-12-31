#![no_std]

mod pre;
mod proc;
mod post;

// ============================================================
// GOS KERNEL TOPOLOGY — k-idt
// This Cypher script documents the plugin's place in the kernel graph.
//
// MERGE (p:Plugin {id: "K_IDT", name: "k-idt"})
// SET p.executor = "k_idt::EXECUTOR_ID", p.node_type = "Service", p.state_schema = "0x2009"
//
// -- Dependencies
// MERGE (dep_K_GDT:Plugin {id: "K_GDT"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_GDT)
// MERGE (dep_K_PIT:Plugin {id: "K_PIT"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_PIT)
// MERGE (dep_K_PS2:Plugin {id: "K_PS2"})
// MERGE (p)-[:DEPENDS_ON]->(dep_K_PS2)
// ============================================================


use core::arch::asm;
use core::arch::global_asm;
use core::arch::naked_asm;
use core::sync::atomic::{AtomicPtr, Ordering};

use x86_64::structures::idt::InterruptDescriptorTable;
use gos_protocol::{
    TrapFrame, TrapVector, HardwareEvent,
    VectorAddress, Signal,
    ExecutorId, NodeExecutorVTable, ExecutorContext, ExecStatus, NodeEvent,
    BuiltinPluginDescriptor, NativeNodeBinding, PluginManifest, GOS_ABI_VERSION,
    PluginId, NodeSpec, RuntimeNodeType, EntryPolicy, PermissionSpec, PermissionKind,
    derive_node_id,
};
use gos_hal::{vaddr, meta};

// ── Node allocation ───────────────────────────────────────────────────────────
pub const NODE_VEC: VectorAddress = VectorAddress::new(1, 4, 0, 0);

pub fn node_ptr() -> *mut u8 { vaddr::resolve_hal_node(NODE_VEC) }

pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.idt");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(idt_on_init),
    on_event: Some(idt_on_event),
    on_suspend: Some(idt_on_suspend),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

// ── Per-CPU trap frame buffer ─────────────────────────────────────────────────
// 4 slots allow nesting: e.g. timer IRQ → page fault → double fault → NMI.
const TRAP_BUF_SLOTS: usize = 4;

#[repr(C, align(64))]
struct TrapBuf {
    frames:  [TrapFrame; TRAP_BUF_SLOTS],
    in_use:  [u8;        TRAP_BUF_SLOTS],
}

static mut TRAP_BUF: TrapBuf = TrapBuf {
    frames:  [TrapFrame::zeroed(0, 0); TRAP_BUF_SLOTS],
    in_use:  [0; TRAP_BUF_SLOTS],
};

// ── TSC snapshot ─────────────────────────────────────────────────────────────
#[inline(always)]
fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)); }
    (hi as u64) << 32 | lo as u64
}

// ── Trap Normalizer ───────────────────────────────────────────────────────────
//
// Three regimes:
//   1. Hardware IRQs (vector >= 32): enqueue a Signal::Interrupt and EOI.
//   2. CPU faults that may fire inside a native dispatch (#PF, #GP, #SS,
//      #DF) — Phase B.4.3 routes these to gos_runtime::dispatch_fault,
//      which calls into the supervisor's ModuleFaultPolicy if a current
//      dispatching instance can be resolved.  Runs on a dedicated IST
//      stack so the handler doesn't trip over the interrupted code's
//      stack state.
//   3. Other exceptions (#BP etc): fall through to enqueue.
const FAULT_PAGE_FAULT: u64 = 14;
const FAULT_GP: u64 = 13;
const FAULT_DOUBLE: u64 = 8;
const FAULT_STACK_SEGMENT: u64 = 12;

#[inline]
fn is_cpu_fault(vector: u64) -> bool {
    matches!(vector, FAULT_PAGE_FAULT | FAULT_GP | FAULT_DOUBLE | FAULT_STACK_SEGMENT)
}

/// # Safety
/// Called only from the kernel's naked assembly trampoline with a valid
/// `TrapFrame` pointer on the interrupt stack; never called from Rust.
#[no_mangle]
pub unsafe extern "C" fn gos_trap_normalizer(frame: *mut TrapFrame) {
    let frame = &mut *frame;

    if frame.vector == TrapVector::PageFault as u64 {
        let cr2: u64;
        asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack));
        frame.set_page_fault_addr(cr2);

        // ADR-019 §五 Phase 1 step G — a CoW-shared page (fork_cow_range,
        // §二) takes a deliberate write fault the first time either side
        // writes it; resolve_cow_write_fault promotes/copies the frame and
        // returns Ok(true) once it's safe to just retry the faulting
        // instruction. CR3 hasn't changed since the fault fired (only the
        // instruction stream did), so the root that's active right now is
        // the one that was active when #PF fired.  Every other fault
        // (i.e. everything today, since nothing sets COW_MARKER yet
        // outside fork_cow_range) takes resolve_cow_write_fault's fast
        // `Ok(false)` exit on its very first check (no COW_MARKER on the
        // faulting PTE) and falls straight through to the unchanged logic
        // below -- this branch is invisible to every non-CoW fault.
        let (active_frame, _) = x86_64::registers::control::Cr3::read();
        let root_phys = active_frame.start_address().as_u64();
        if let Ok(true) = unsafe { k_vmm::resolve_cow_write_fault(root_phys, cr2) } {
            return;
        }
    }

    // Find the first free slot; fall back to slot 0 if all are in use.
    let mut slot = 0usize;
    for i in 0..TRAP_BUF_SLOTS {
        if TRAP_BUF.in_use[i] == 0 {
            slot = i;
            break;
        }
    }
    TRAP_BUF.frames[slot] = *frame;
    TRAP_BUF.in_use[slot] = 1;

    let buf_token: u64 = slot as u64;
    let event = HardwareEvent::from_trap(frame, buf_token, rdtsc());

    // Before the EOI, so a device cannot raise its line again until the top
    // half has emptied it.
    gos_runtime::run_irq_top_half(event.vector);

    if is_cpu_fault(frame.vector) {
        // Phase B.4.3: attribute the fault to the currently-dispatching
        // instance and let the supervisor's fault policy decide what to
        // do (restart / degrade / panic).  If no dispatch is active the
        // fault was kernel-internal and the dispatch hook is a no-op.
        if let Some(instance_id) = gos_runtime::dispatching_instance() {
            gos_runtime::dispatch_fault(instance_id);
        }
        // We still post a signal so observers (shell, control-plane)
        // see the trap; the supervisor's degrade path will have torn
        // the offending instance down by the time pump() picks it up.
        let signal = Signal::Interrupt { irq: event.vector };
        gos_runtime::post_irq_signal(event.vector, signal);
    } else {
        let signal = Signal::Interrupt { irq: event.vector };
        gos_runtime::post_irq_signal(event.vector, signal);
    }

    if frame.trap_vector().is_irq() {
        let mut master = x86_64::instructions::port::Port::<u8>::new(0x20);
        master.write(0x20);
        if frame.vector >= 40 {
            let mut slave = x86_64::instructions::port::Port::<u8>::new(0xA0);
            slave.write(0x20);
        }
    }

    TRAP_BUF.in_use[slot] = 0;
}

// ── Assembly Trampolines ─────────────────────────────────────────────────────

#[repr(C)]
pub struct RawStack {
    pub r15: u64, pub r14: u64, pub r13: u64, pub r12: u64,
    pub r11: u64, pub r10: u64, pub r9:  u64, pub r8:  u64,
    pub rdi: u64, pub rsi: u64, pub rbp: u64, pub rbx: u64,
    pub rdx: u64, pub rcx: u64, pub rax: u64,
    pub vector: u64, pub error_code: u64,
    pub rip: u64, pub cs: u64, pub rflags: u64, pub rsp: u64, pub ss: u64,
}

/// Gets registers and `fxsave` area of whatever ring 3 was doing.
pub type UserTrap = fn(&RawStack, &[u8; 512]);

/// The [`UserTrap`] of whoever runs programs in ring 3, or null.
static USER_TRAP: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Offer interrupts and faults from ring 3 to `hook`.  It need not return: then
/// the interrupt has been acknowledged already.  If it returns, the trap is
/// handled as usual.
pub fn set_user_trap(hook: UserTrap) {
    USER_TRAP.store(hook as *mut (), Ordering::Release);
}

const FIRST_IRQ: u64 = 32;

fn offer_to_user_trap(raw: &RawStack) {
    let hook = USER_TRAP.load(Ordering::Acquire);
    if hook.is_null() {
        return;
    }
    // SAFETY: `set_user_trap` stored it; `irq_common_save` put the fxsave area
    // right below the registers.
    let (hook, fx) = unsafe {
        (core::mem::transmute::<*mut (), UserTrap>(hook), &*core::ptr::from_ref(raw).cast::<[u8; 512]>().sub(1))
    };
    hook(raw, fx);
}

#[no_mangle]
extern "C" fn rust_trap_handler(raw: *const RawStack) {
    let raw = unsafe { &*raw };
    let from_user = raw.cs & 3 == 3;
    if from_user && raw.vector < FIRST_IRQ {
        offer_to_user_trap(raw);
    }
    if !from_user && matches!(raw.vector, 0 | 4..=7 | 16 | 17 | 19) {
        // Returning would run the same instruction again, for ever.
        panic!("CPU exception {} at {:#x}", raw.vector, raw.rip);
    }
    let mut frame = TrapFrame::zeroed(raw.vector, raw.error_code);
    frame.r15 = raw.r15; frame.r14 = raw.r14; frame.r13 = raw.r13; frame.r12 = raw.r12;
    frame.r11 = raw.r11; frame.r10 = raw.r10; frame.r9  = raw.r9;  frame.r8  = raw.r8;
    frame.rdi = raw.rdi; frame.rsi = raw.rsi; frame.rbp = raw.rbp; frame.rbx = raw.rbx;
    frame.rdx = raw.rdx; frame.rcx = raw.rcx; frame.rax = raw.rax;
    
    frame.rip = raw.rip;
    frame.cs = raw.cs;
    frame.rflags = raw.rflags;
    frame.rsp = raw.rsp;
    frame.ss = raw.ss;

    unsafe { gos_trap_normalizer(&mut frame); }
    if from_user && raw.vector >= FIRST_IRQ {
        offer_to_user_trap(raw);
    }
}

global_asm!(
    ".global irq_common_save",
    "irq_common_save:",
    "push rax",
    "push rcx",
    "push rdx",
    "push rbx",
    "push rbp",
    "push rsi",
    "push rdi",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    // The Rust handler is compiled with SSE and overwrites xmm registers that
    // the interrupted code (the software renderer above all) is using.  RSP is
    // 16-byte aligned here: the CPU aligns it, then 22 qwords are pushed.
    "sub rsp, 512",
    "fxsave64 [rsp]",
    "cld",
    "call rust_trap_handler",
    "fxrstor64 [rsp]",
    "add rsp, 512",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rbp",
    "pop rbx",
    "pop rdx",
    "pop rcx",
    "pop rax",
    "add rsp, 16",
    "iretq"
);

macro_rules! exc_handler_noerr {
    ($name:ident, $vec:expr) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!(
                "push 0",
                concat!("push ", $vec),
                "jmp irq_common_save",
            )
        }
    };
}

macro_rules! exc_handler_err {
    ($name:ident, $vec:expr) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!(
                concat!("push ", $vec),
                "jmp irq_common_save",
            )
        }
    };
}

macro_rules! irq_handler {
    ($name:ident, $vec:expr) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!(
                "push 0",
                concat!("push ", $vec),
                "jmp irq_common_save",
            )
        }
    };
}

exc_handler_noerr!(handle_divide_error, 0);
exc_handler_noerr!(handle_debug, 1);
exc_handler_noerr!(handle_breakpoint, 3);
exc_handler_noerr!(handle_overflow, 4);
exc_handler_noerr!(handle_bound_range, 5);
exc_handler_noerr!(handle_invalid_opcode, 6);
exc_handler_noerr!(handle_device_not_available, 7);
exc_handler_err!(handle_segment_not_present, 11);
exc_handler_noerr!(handle_x87, 16);
exc_handler_err!(handle_alignment_check, 17);
exc_handler_noerr!(handle_simd, 19);
exc_handler_err!(handle_page_fault, 14);
exc_handler_err!(handle_general_protection, 13);
exc_handler_err!(handle_double_fault, 8); // Double fault pushes error code 0
exc_handler_err!(handle_stack_segment, 12); // Stack-segment fault

irq_handler!(handle_irq_timer,    32);
irq_handler!(handle_irq_keyboard, 33);
irq_handler!(handle_irq_cascade,  34);
irq_handler!(handle_irq_mouse,    44);

// ── Native Executor ───────────────────────────────────────────────────────────

pub fn idt() -> &'static InterruptDescriptorTable {
    unsafe {
        let p = node_ptr();
        if p.is_null() { panic!("K_IDT not initialised"); }
        &*(p.add(1024) as *mut InterruptDescriptorTable)
    }
}

/// Phase G.1 — synchronous IDT setup, callable directly from the
/// kernel-tier boot init pass (before interrupts).  `idt_on_init`
/// below is a thin wrapper for the runtime-dispatch path; both end
/// up calling this.  Idempotent: re-running with the same IDT layout
/// is harmless because `lidt` just reloads.
///
/// # Safety
/// Must be called with the GDT and TSS already loaded (GDT provides the
/// code/stack selectors the IDT entries reference).  The node arena must
/// have been initialised so `node_ptr()` returns a valid allocation large
/// enough to hold the IDT.
// The transmutes cast our naked-asm entry stubs to the handler-func types
// expected by x86_64::idt.  Both sides are function-pointer-sized; the
// destination types are x86_64 crate internals not re-exported for direct use.
#[allow(clippy::missing_transmute_annotations)]
pub unsafe fn init_idt() {
    let p = node_ptr();
    meta::burn_node_metadata(p, "HAL", "IDT");

    let mut idt = InterruptDescriptorTable::new();

    // Programs in ring 3 may use `int3`.
    idt.breakpoint
        .set_handler_fn(core::mem::transmute::<*const (), _>(handle_breakpoint as *const ()))
        .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    idt.divide_error.set_handler_fn(core::mem::transmute::<*const (), _>(handle_divide_error as *const ()));
    idt.debug.set_handler_fn(core::mem::transmute::<*const (), _>(handle_debug as *const ()));
    idt.overflow.set_handler_fn(core::mem::transmute::<*const (), _>(handle_overflow as *const ()));
    idt.bound_range_exceeded.set_handler_fn(core::mem::transmute::<*const (), _>(handle_bound_range as *const ()));
    idt.invalid_opcode.set_handler_fn(core::mem::transmute::<*const (), _>(handle_invalid_opcode as *const ()));
    idt.device_not_available.set_handler_fn(core::mem::transmute::<*const (), _>(handle_device_not_available as *const ()));
    idt.segment_not_present.set_handler_fn(core::mem::transmute::<*const (), _>(handle_segment_not_present as *const ()));
    idt.x87_floating_point.set_handler_fn(core::mem::transmute::<*const (), _>(handle_x87 as *const ()));
    idt.alignment_check.set_handler_fn(core::mem::transmute::<*const (), _>(handle_alignment_check as *const ()));
    idt.simd_floating_point.set_handler_fn(core::mem::transmute::<*const (), _>(handle_simd as *const ()));
    // Phase B.4.3: route the fault classes that may fire inside a native
    // dispatch onto dedicated IST stacks (allocated in k-gdt) so the
    // handler executes on a known-good stack regardless of the
    // interrupted code's stack state.
    idt.page_fault
        .set_handler_fn(core::mem::transmute::<*const (), _>(handle_page_fault as *const ()))
        .set_stack_index(k_gdt::PAGE_FAULT_IST_INDEX);
    idt.general_protection_fault
        .set_handler_fn(core::mem::transmute::<*const (), _>(handle_general_protection as *const ()))
        .set_stack_index(k_gdt::GENERAL_PROTECTION_IST_INDEX);
    idt.stack_segment_fault
        .set_handler_fn(core::mem::transmute::<*const (), _>(handle_stack_segment as *const ()))
        .set_stack_index(k_gdt::STACK_SEGMENT_IST_INDEX);
    idt.double_fault
        .set_handler_fn(core::mem::transmute::<*const (), _>(handle_double_fault as *const ()))
        .set_stack_index(k_gdt::DOUBLE_FAULT_IST_INDEX);

    idt[32].set_handler_fn(core::mem::transmute::<*const (), _>(handle_irq_timer as *const ()));
    idt[33].set_handler_fn(core::mem::transmute::<*const (), _>(handle_irq_keyboard as *const ()));
    idt[34].set_handler_fn(core::mem::transmute::<*const (), _>(handle_irq_cascade as *const ()));
    idt[44].set_handler_fn(core::mem::transmute::<*const (), _>(handle_irq_mouse as *const ()));

    let state_ptr = p.add(1024) as *mut InterruptDescriptorTable;
    core::ptr::write(state_ptr, idt);

    crate::idt().load();
}

unsafe extern "C" fn idt_on_init(_ctx: *mut ExecutorContext) -> ExecStatus {
    unsafe { init_idt(); }
    ExecStatus::Done
}

unsafe extern "C" fn idt_on_event(_ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    // Interrupt dispatch is handled by assembly trampolines, not by on_event.
    let Some(input) = pre::prepare(event) else { return ExecStatus::Done; };
    let Some(output) = proc::process(input) else { return ExecStatus::Done; };
    post::emit(output)
}

unsafe extern "C" fn idt_on_suspend(_ctx: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}

// ── Plugin Descriptor ────────────────────────────────────────────────────────

const IDT_PERMS: &[PermissionSpec] = &[
    PermissionSpec { kind: PermissionKind::IrqBind, arg0: u64::MAX, arg1: 0 },
];

pub const PLUGIN_DESCRIPTOR: BuiltinPluginDescriptor = BuiltinPluginDescriptor {
    manifest: PluginManifest {
        abi_version: GOS_ABI_VERSION,
        plugin_id: PluginId::from_ascii("K_IDT"),
        name: "K_IDT",
        version: 1,
        depends_on: &[PluginId::from_ascii("K_GDT"), PluginId::from_ascii("K_PIT"), PluginId::from_ascii("K_PS2")],
        permissions: IDT_PERMS,
        exports: &[],
        imports: &[],
        nodes: &[NodeSpec {
            node_id: derive_node_id(PluginId::from_ascii("K_IDT"), "idt.entry"),
            local_node_key: "idt.entry",
            node_type: RuntimeNodeType::Service,
            entry_policy: EntryPolicy::Bootstrap,
            executor_id: EXECUTOR_ID,
            state_schema_hash: 0x2009,
            permissions: IDT_PERMS,
            exports: &[],
            vector_ref: None,
        }],
        edges: &[],
        signature: None,
        policy_hash: [0; 16],
    },
    granted_permissions: IDT_PERMS,
    nodes: &[NativeNodeBinding {
        vector: NODE_VEC,
        local_node_key: "idt.entry",
        executor: EXECUTOR_VTABLE,
    }],
    register_hook: None,
};
