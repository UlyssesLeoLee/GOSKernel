//! i8042 output buffer, emptied in interrupt context.
//!
//! The controller holds one byte for the keyboard and mouse together and raises
//! no further interrupt until it is read.  Leaving that read to a node's
//! `on_event` therefore limits input to one byte per frame.  The top half here
//! only moves bytes into a ring; decoding stays in the k-ps2 and k-mouse nodes.

use core::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize, Ordering};
use x86_64::instructions::port::Port;

const DATA_PORT: u16 = 0x60;
const STATUS_PORT: u16 = 0x64;
const STATUS_OUTPUT_FULL: u8 = 0x01;
const STATUS_AUX: u8 = 0x20;

const RING_LEN: usize = 256;

/// Lock-free ring: one producer (interrupt context), one consumer (the node).
pub struct ByteRing {
    bytes: [AtomicU8; RING_LEN],
    /// Free-running; the slot is the value modulo `RING_LEN`.
    head: AtomicUsize,
    tail: AtomicUsize,
    dropped: AtomicU32,
}

impl ByteRing {
    pub const fn new() -> Self {
        ByteRing {
            bytes: [const { AtomicU8::new(0) }; RING_LEN],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            dropped: AtomicU32::new(0),
        }
    }

    /// Producer side.  A full ring drops the new byte and counts it.
    pub fn push(&self, byte: u8) {
        let head = self.head.load(Ordering::Relaxed);
        if head.wrapping_sub(self.tail.load(Ordering::Acquire)) == RING_LEN {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.bytes[head % RING_LEN].store(byte, Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
    }

    /// Consumer side.
    pub fn pop(&self) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let byte = self.bytes[tail % RING_LEN].load(Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(byte)
    }

    pub fn is_empty(&self) -> bool {
        self.tail.load(Ordering::Relaxed) == self.head.load(Ordering::Acquire)
    }

    /// Bytes the consumer has taken since boot.
    pub fn consumed(&self) -> usize {
        self.tail.load(Ordering::Relaxed)
    }

    /// Bytes lost to a full ring since boot.
    pub fn dropped(&self) -> u32 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Default for ByteRing {
    fn default() -> Self {
        Self::new()
    }
}

pub static KEYBOARD: ByteRing = ByteRing::new();
pub static MOUSE: ByteRing = ByteRing::new();

/// Sort one received byte into the ring of the device that sent it.
pub fn accept(status: u8, byte: u8) {
    if status & STATUS_AUX != 0 {
        MOUSE.push(byte);
    } else {
        KEYBOARD.push(byte);
    }
}

/// Top half for both the keyboard and the mouse vector.  Reads at most one
/// byte: each byte raises its own interrupt, so the subscriber that is about
/// to be signalled is the one the byte belongs to.
pub fn top_half() {
    // SAFETY: port reads on the PS/2 controller; no memory is touched.
    unsafe {
        let status = Port::<u8>::new(STATUS_PORT).read();
        if status & STATUS_OUTPUT_FULL != 0 {
            accept(status, Port::<u8>::new(DATA_PORT).read());
        }
    }
}
