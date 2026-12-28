#![no_std]

extern crate alloc;

mod pre;
mod proc;
mod post;

// ============================================================
// GOS KERNEL TOPOLOGY — k-ime
// This Cypher script documents the plugin's place in the kernel graph.
//
// MERGE (p:Plugin {id: "K_IME", name: "k-ime"})
// SET p.executor = "k_ime::EXECUTOR_ID", p.node_type = "Router", p.state_schema = "0x2011"
//
// -- Hardware Resources
//
// -- Exported Capabilities (APIs)
// MERGE (cap_ime_control:Capability {namespace: "ime", name: "control"})
// MERGE (p)-[:EXPORTS]->(cap_ime_control)
//
// -- Imported Capabilities (Dependencies)
// MERGE (cap_shell_input:Capability {namespace: "shell", name: "input"})
// MERGE (p)-[:IMPORTS]->(cap_shell_input)
//
// Two compositions live here, one for the shell and one for the desktop's text
// fields.  The shell sends its letters as Data signals and gets bytes back; the
// desktop's keys pass through `gos_hal::keys`, with a Data signal from
// `input.focus` as the doorbell.  What a user teaches the engine is kept by the file graph, as
// weighted edges from readings to words.
// ============================================================


use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use gos_hal::ngr;
use gos_ime::Engine;
use gos_protocol::{
    ExecStatus, ExecutorContext, ExecutorId,
    KernelAbi, NodeEvent, NodeExecutorVTable, Signal, VectorAddress,
};

pub const NODE_VEC: VectorAddress = VectorAddress::new(6, 3, 0, 0);
pub const EXECUTOR_ID: ExecutorId = ExecutorId::from_ascii("native.ime");
pub const EXECUTOR_VTABLE: NodeExecutorVTable = NodeExecutorVTable {
    executor_id: EXECUTOR_ID,
    on_init: Some(ime_on_init),
    on_event: Some(ime_on_event),
    on_suspend: Some(ime_on_suspend),
    on_resume: None,
    on_teardown: None,
    on_telemetry: None,
};

struct ImeState {
    shell_target: u64,
}

struct Service {
    desktop: Engine,
    shell: Engine,
    /// Choices of the desktop's user not yet stored in the file graph.
    learned: Vec<(String, String)>,
}

/// Outside the node's state because the desktop draws from it.  Built on first
/// use: it needs the heap, which comes up after this node is registered.
static SERVICE: spin::Mutex<Option<Service>> = spin::Mutex::new(None);

/// Copy of the desktop engine's mode.
static COMPOSES: AtomicBool = AtomicBool::new(false);
/// Signals from the desktop dealt with.
static ANSWERED: AtomicU32 = AtomicU32::new(0);

fn with_service<R>(f: impl FnOnce(&mut Service) -> R) -> R {
    let mut guard = SERVICE.lock();
    f(guard.get_or_insert_with(|| Service {
        desktop: Engine::default(),
        shell: Engine::default(),
        learned: Vec::new(),
    }))
}

/// Does the desktop's composition want to see the keys first?
pub fn composes() -> bool {
    COMPOSES.load(Relaxed)
}

/// How many of the desktop's signals have been dealt with, ever.
pub fn answered() -> u32 {
    ANSWERED.load(Relaxed)
}

/// Read the desktop's composition, to draw it.
pub fn with_desktop<R>(f: impl FnOnce(&Engine) -> R) -> R {
    with_service(|s| f(&s.desktop))
}

/// Readings and words chosen since the last call.
pub fn take_learned() -> Vec<(String, String)> {
    with_service(|s| core::mem::take(&mut s.learned))
}

/// Restore the weight of a word learned earlier.
pub fn teach(reading: &str, word: &str, weight: u32) {
    with_service(|s| {
        s.desktop.teach(reading, word, weight);
        s.shell.teach(reading, word, weight);
    });
}

unsafe fn state_mut(ctx: *mut ExecutorContext) -> &'static mut ImeState {
    let ctx = unsafe { &mut *ctx };
    unsafe { &mut *(ctx.state_ptr as *mut ImeState) }
}

fn abi_from_ctx(ctx: *mut ExecutorContext) -> &'static KernelAbi {
    let ctx_ref = unsafe { &*ctx };
    unsafe { &*ctx_ref.abi }
}

fn post_shell_byte(target: u64, byte: u8) {
    if target == 0 {
        return;
    }
    ngr::post_signal(
        VectorAddress::from_u64(target),
        Signal::Data {
            from: NODE_VEC.as_u64(),
            byte,
        },
    );
}

unsafe extern "C" fn ime_on_init(ctx: *mut ExecutorContext) -> ExecStatus {
    let shell_target = {
        let abi = abi_from_ctx(ctx);
        if let Some(resolve_capability) = abi.resolve_capability {
            unsafe {
                resolve_capability(
                    b"shell".as_ptr(),
                    b"shell".len(),
                    b"input".as_ptr(),
                    b"input".len(),
                )
            }
        } else {
            0
        }
    };

    unsafe {
        core::ptr::write(
            (*ctx).state_ptr as *mut ImeState,
            ImeState { shell_target },
        );
    }
    ExecStatus::Done
}

unsafe extern "C" fn ime_on_event(ctx: *mut ExecutorContext, event: *const NodeEvent) -> ExecStatus {
    // ── Pre-processing: lazy resolve shell target, decode signal ──────────────
    let Some(input) = (unsafe { pre::prepare(ctx, event) }) else {
        return ExecStatus::Done;
    };
    // ── Main processing: run IME state machine ────────────────────────────────
    let output = proc::process(input);
    // ── Post-processing: emit bytes to Shell ──────────────────────────────────
    unsafe { post::emit(ctx, &output) }
}

unsafe extern "C" fn ime_on_suspend(_ctx: *mut ExecutorContext) -> ExecStatus {
    ExecStatus::Done
}
