// ── Main processing ───────────────────────────────────────────────────────────
// Responsibility: accumulate 3- or 4-byte PS/2 mouse packets and compute pointer motion.
// Emits a PointerUpdate when a complete, valid packet is received or on flush.

use core::sync::atomic::Ordering;
use gos_protocol::ExecutorContext;

/// A ready-to-emit pointer state update.
pub struct Output {
    pub col: u8,
    pub row: u8,
    pub visible: u8,
}

/// Process the input and produce a pointer update if ready.
pub unsafe fn process(ctx: *mut ExecutorContext, input: super::pre::Input) -> Option<Output> {
    match input {
        super::pre::Input::FlushMotion => {
            flush_motion(ctx)
        }
        super::pre::Input::PacketBytes => {
            // Apply every queued packet, but redraw the pointer only once.
            let mut latest = None;
            while let Some(byte) = gos_hal::i8042::MOUSE.pop() {
                latest = accumulate_byte(ctx, byte).or(latest);
            }
            latest
        }
    }
}

/// Flush accumulated deltas to the display immediately.
fn flush_motion(ctx: *mut ExecutorContext) -> Option<Output> {
    let state = unsafe { super::state_mut(ctx) };
    let dx = super::PENDING_DX.swap(0, Ordering::Relaxed);
    let dy = super::PENDING_DY.swap(0, Ordering::Relaxed);
    let buttons = super::PENDING_BUTTONS.load(Ordering::Relaxed);

    if dx == 0 && dy == 0 && buttons == state.buttons {
        return None;
    }

    apply_delta(state, dx, dy, buttons);
    Some(Output { col: state.col, row: state.row, visible: state.visible })
}

/// Accumulate a PS/2 packet byte.  Returns `Some` when a complete, valid
/// packet has been assembled and deltas applied.
fn accumulate_byte(ctx: *mut ExecutorContext, byte: u8) -> Option<Output> {
    let slot = super::PACKET_INDEX.load(Ordering::Relaxed);
    match slot {
        0 => {
            // PS/2 mouse packet byte 0 ALWAYS has bit 3 (0x08) set. If a byte
            // arrives at slot 0 without it, the stream is misaligned — a byte
            // was dropped or an extra one arrived (e.g. the PS/2 output FIFO
            // overran while the slow software renderer delayed IRQ servicing).
            // Discard this stray byte and STAY at slot 0 to resync. Without
            // this, the misalignment persists and movement bytes (dx/dy) get
            // shifted into the button slot, producing phantom button bits —
            // including spurious right-clicks, which toggle the console overlay
            // and make its green background flicker in and out.
            if byte & 0x08 == 0 {
                return None;
            }
            super::PACKET0.store(byte, Ordering::Relaxed);
            super::PACKET_INDEX.store(1, Ordering::Relaxed);
            None
        }
        1 => { super::PACKET1.store(byte, Ordering::Relaxed); super::PACKET_INDEX.store(2, Ordering::Relaxed); None }
        2 if super::PACKET_LEN.load(Ordering::Relaxed) == 4 => {
            super::PACKET2.store(byte, Ordering::Relaxed);
            super::PACKET_INDEX.store(3, Ordering::Relaxed);
            None
        }
        _ => {
            if slot == 2 {
                super::PACKET2.store(byte, Ordering::Relaxed);
            } else {
                // Positive is towards the user.
                super::MOTION_WHEEL.fetch_sub(i32::from(byte as i8), Ordering::Relaxed);
            }
            super::PACKET_INDEX.store(0, Ordering::Relaxed);

            let p0 = super::PACKET0.load(Ordering::Relaxed);
            let p1 = super::PACKET1.load(Ordering::Relaxed);
            let p2 = super::PACKET2.load(Ordering::Relaxed);

            if (p0 & 0x08) != 0 && (p0 & 0xC0) == 0 {
                super::PENDING_DX.fetch_add(delta(p1, p0 & 0x10 != 0), Ordering::Relaxed);
                super::PENDING_DY.fetch_add(delta(p2, p0 & 0x20 != 0), Ordering::Relaxed);
                super::PENDING_BUTTONS.store(p0 & 0x07, Ordering::Relaxed);

                let dx = super::PENDING_DX.swap(0, Ordering::Relaxed);
                let dy = super::PENDING_DY.swap(0, Ordering::Relaxed);
                let buttons = super::PENDING_BUTTONS.load(Ordering::Relaxed);

                let state = unsafe { super::state_mut(ctx) };
                if dx != 0 || dy != 0 || buttons != state.buttons {
                    apply_delta(state, dx, dy, buttons);
                    return Some(Output { col: state.col, row: state.row, visible: state.visible });
                }
            }
            None
        }
    }
}

/// PS/2 deltas are 9-bit: the sign lives in the first packet byte.  Reading the
/// data byte alone as `i8` would reverse any movement beyond +127 or -128.
pub fn delta(low: u8, negative: bool) -> i32 {
    low as i32 - if negative { 256 } else { 0 }
}

fn apply_delta(state: &mut super::MouseState, dx: i32, dy: i32, buttons: u8) {
    state.x_px = super::clamp(state.x_px + dx, 0, 639);
    state.y_px = super::clamp(state.y_px - dy, 0, 399);
    state.col = (state.x_px / 8) as u8;
    state.row = (state.y_px / 16) as u8;
    state.buttons = buttons;
    state.visible = 1;
    // Mirror relative motion into the global accumulators for the 3D UI camera.
    super::MOTION_DX.fetch_add(dx, Ordering::Relaxed);
    super::MOTION_DY.fetch_add(dy, Ordering::Relaxed);
    super::MOTION_BTN.store(buttons, Ordering::Relaxed);
    // Phase I.3.11 — publish to the shared atomics consumed by the
    // mode-13h painter.  640×400 -> 320×200 halve.
    super::MOUSE_X.store(state.x_px / 2, Ordering::Relaxed);
    super::MOUSE_Y.store(state.y_px / 2, Ordering::Relaxed);
    super::MOUSE_BUTTONS.store(buttons, Ordering::Relaxed);
}
