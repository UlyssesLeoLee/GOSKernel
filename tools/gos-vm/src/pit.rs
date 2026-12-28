//! 8254 channel 0 as a periodic IRQ0 source. Channels 1 and 2 are ignored:
//! the kernel never programs them.

use std::time::{Duration, Instant};

const BASE_HZ: u64 = 1_193_182;

pub struct Pit {
    start: Instant,
    fired: u64,
    divisor: u32,
    latch_low: Option<u8>,
    running: bool,
}

impl Pit {
    pub fn new(now: Instant) -> Self {
        Pit { start: now, fired: 0, divisor: 0x1_0000, latch_low: None, running: false }
    }

    pub fn write(&mut self, port: u16, val: u8, now: Instant) {
        match port {
            0x43 if val >> 6 == 0 => {
                self.latch_low = None;
                self.running = false;
            }
            0x40 => match self.latch_low.take() {
                None => self.latch_low = Some(val),
                Some(low) => {
                    let raw = u16::from_le_bytes([low, val]) as u32;
                    self.divisor = if raw == 0 { 0x1_0000 } else { raw };
                    self.start = now;
                    self.fired = 0;
                    self.running = true;
                }
            },
            _ => {}
        }
    }

    pub fn period(&self) -> Duration {
        Duration::from_nanos(self.divisor as u64 * 1_000_000_000 / BASE_HZ)
    }

    /// Number of output edges since the last call. Derived from elapsed time,
    /// so rounding never accumulates into drift.
    pub fn elapsed_edges(&mut self, now: Instant) -> u64 {
        if !self.running {
            return 0;
        }
        let nanos = now.saturating_duration_since(self.start).as_nanos();
        let total = (nanos * BASE_HZ as u128 / (self.divisor as u128 * 1_000_000_000)) as u64;
        let new = total - self.fired;
        self.fired = total;
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_at_the_rate_k_pit_programs() {
        let t0 = Instant::now();
        let mut pit = Pit::new(t0);
        assert_eq!(pit.elapsed_edges(t0 + Duration::from_secs(1)), 0, "idle until programmed");
        let divisor = (BASE_HZ / 120) as u16; // k_pit::init_pit_hz(120)
        pit.write(0x43, 0x36, t0);
        pit.write(0x40, divisor as u8, t0);
        pit.write(0x40, (divisor >> 8) as u8, t0);
        let edges: u64 = (1..=1000)
            .map(|ms| pit.elapsed_edges(t0 + Duration::from_millis(ms * 10)))
            .sum();
        assert_eq!(edges, 1200, "10 s at 120 Hz");
        assert!((8.3..8.4).contains(&(pit.period().as_secs_f64() * 1e3)));
    }
}
