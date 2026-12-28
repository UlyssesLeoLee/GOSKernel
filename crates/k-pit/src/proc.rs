// ── Main processing ───────────────────────────────────────────────────────────
// Responsibility: advance the tick counter by every interrupt since the last
// dispatch.  A slow frame may put a dozen of them behind a single signal.

use core::sync::atomic::Ordering;

pub struct Output {
    pub irq: u8,
    /// Tick counter before and after this dispatch.
    pub from: usize,
    pub to: usize,
}

pub fn process(input: super::pre::Input) -> Option<Output> {
    let elapsed = gos_runtime::take_irq_count(input.irq) as usize;
    if elapsed == 0 {
        return None;
    }
    let from = super::ticks().fetch_add(elapsed, Ordering::Relaxed);
    Some(Output { irq: input.irq, from, to: from.wrapping_add(elapsed) })
}
