// ── Post-processing ───────────────────────────────────────────────────────────
// Responsibility: forward the composed text to the Shell node.

use gos_protocol::{ExecStatus, ExecutorContext};

pub unsafe fn emit(ctx: *mut ExecutorContext, text: &str) -> ExecStatus {
    // SAFETY: the caller passes the context of the running dispatch.
    let target = unsafe { super::state_mut(ctx) }.shell_target;
    for b in text.bytes() {
        super::post_shell_byte(target, b);
    }
    ExecStatus::Done
}
