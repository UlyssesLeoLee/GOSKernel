//! A clock finer than the 120 Hz tick, and random numbers.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

static RATE: AtomicU64 = AtomicU64::new(3_000);
/// Length of a tick of the 120 Hz timer.
const TICK_NS: u64 = 1_000_000_000 / 120;
/// The tick seen last, and the cycle count when it was first seen.
static TICK: AtomicU64 = AtomicU64::new(u64::MAX);
static TICK_START: AtomicU64 = AtomicU64::new(0);
/// The latest answer.
static NOW: AtomicU64 = AtomicU64::new(0);
static SEED: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

fn cycles() -> u64 {
    // SAFETY: RDTSC has no preconditions.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// The kernel's measured cycles per microsecond.
pub fn set_rate(cycles_per_us: u64) {
    RATE.store(cycles_per_us.max(1), Relaxed);
}

/// Nanoseconds since the start.  The timer's ticks count; cycles only divide
/// the time between two of them, so a wrong rate cannot add up.
/// Never goes back.  Only the main loop calls it.
pub fn now() -> u64 {
    let (tick, tsc) = (gos_runtime::pit_tick_count(), cycles());
    if TICK.swap(tick, Relaxed) != tick {
        TICK_START.store(tsc, Relaxed);
    }
    let within = u128::from(tsc.saturating_sub(TICK_START.load(Relaxed))) * 1000 / u128::from(RATE.load(Relaxed));
    let now = tick * TICK_NS + within.min(u128::from(TICK_NS) - 1) as u64;
    NOW.fetch_max(now, Relaxed).max(now)
}

pub fn random() -> u64 {
    let mut v = SEED.load(Relaxed) ^ cycles();
    // SAFETY: CPUID has no preconditions here.
    #[allow(unused_unsafe)]
    let has_rdrand = unsafe { core::arch::x86_64::__cpuid(1) }.ecx & 1 << 30 != 0;
    if has_rdrand {
        let r: u64;
        // SAFETY: the instruction exists; a failure leaves 0, which only adds nothing.
        unsafe { core::arch::asm!("rdrand {}", out(reg) r, options(nomem, nostack)) };
        v ^= r;
    }
    v = (v ^ v >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ v >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    v ^= v >> 31;
    SEED.store(v, Relaxed);
    v
}
