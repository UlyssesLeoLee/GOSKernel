// ── Pre-processing ────────────────────────────────────────────────────────────
// Responsibility: classify the incoming signal.
// Three signal kinds are handled:
//   Spawn    → flush accumulated delta to the display (pointer sync).
//   Interrupt { MOUSE_IRQ } → assemble the bytes queued by the IRQ top half.
//   All others are silently ignored.

use gos_protocol::{packet_to_signal, NodeEvent, Signal};

const MOUSE_IRQ: u8 = k_pic::InterruptIndex::Mouse as u8;

/// The decoded pre-processing output.
pub enum Input {
    /// Flush accumulated pointer deltas to the display.
    FlushMotion,
    /// Raw PS/2 mouse bytes are waiting in the ring.
    PacketBytes,
}

pub fn prepare(event: *const NodeEvent) -> Option<Input> {
    let signal = unsafe { packet_to_signal((*event).signal) };
    match signal {
        Signal::Spawn { .. } => Some(Input::FlushMotion),
        Signal::Interrupt { irq } if irq == MOUSE_IRQ => Some(Input::PacketBytes),
        _ => None,
    }
}
