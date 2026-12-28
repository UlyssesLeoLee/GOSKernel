//! TSC-to-microsecond conversion for the timing logs, calibrated against the PIT.

use core::sync::atomic::{AtomicU64, Ordering};

const PIT_HZ: u64 = 120;
/// Quarter of a second: tick granularity is then below 4 %.
const MIN_TICKS: u64 = PIT_HZ / 4;
/// Assumed until enough ticks have passed.
const DEFAULT_CYCLES_PER_US: u64 = 3_000;

static START_TSC: AtomicU64 = AtomicU64::new(0);
static START_TICK: AtomicU64 = AtomicU64::new(0);
static CYCLES_PER_US: AtomicU64 = AtomicU64::new(0);

pub fn cycles() -> u64 {
    // SAFETY: RDTSC has no preconditions.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Call once, right after interrupts are enabled.
pub fn start() {
    START_TICK.store(gos_runtime::pit_tick_count(), Ordering::Relaxed);
    START_TSC.store(cycles(), Ordering::Relaxed);
}

pub fn micros(tsc_delta: u64) -> u64 {
    tsc_delta / cycles_per_us()
}

pub fn cycles_per_us() -> u64 {
    let known = CYCLES_PER_US.load(Ordering::Relaxed);
    if known != 0 {
        return known;
    }
    let ticks = gos_runtime::pit_tick_count() - START_TICK.load(Ordering::Relaxed);
    if ticks < MIN_TICKS {
        return DEFAULT_CYCLES_PER_US;
    }
    let elapsed_us = ticks * 1_000_000 / PIT_HZ;
    let rate = (cycles().wrapping_sub(START_TSC.load(Ordering::Relaxed)) / elapsed_us).max(1);
    CYCLES_PER_US.store(rate, Ordering::Relaxed);
    rate
}
