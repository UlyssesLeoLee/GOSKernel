// ── Pre-processing ────────────────────────────────────────────────────────────
// Responsibility: validate the incoming NodeEvent, confirm it is a PS/2
// keyboard IRQ, and take the next raw scancode queued by the IRQ top half.

use gos_protocol::{packet_to_signal, NodeEvent, Signal};

/// The decoded pre-processing output: a raw scancode byte ready for decoding.
pub struct Input {
    pub scancode: u8,
}

/// Validate the event is a keyboard IRQ and take one scancode.
/// Returns `None` for any non-keyboard signal, or when nothing is queued.
pub unsafe fn prepare(event: *const NodeEvent) -> Option<Input> {
    let signal = packet_to_signal(unsafe { (*event).signal });
    let Signal::Interrupt { irq } = signal else {
        return None;
    };
    if irq != k_pic::InterruptIndex::Keyboard.as_u8() {
        return None;
    }
    let scancode = gos_hal::i8042::KEYBOARD.pop()?;
    Some(Input { scancode })
}
