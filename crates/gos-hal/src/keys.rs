//! Decoded key presses on their way from the keyboard to the desktop.
//!
//! Like `i8042`, a ring carries the payload and a signal along a route edge
//! wakes the reader.  Producer and consumer both run on the main loop.

use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, AtomicUsize, Ordering::Relaxed};
use gos_protocol::keys::KeyPress;

const RING_LEN: usize = 256;

pub struct KeyRing {
    words: [AtomicU32; RING_LEN],
    /// Free-running; the slot is the value modulo `RING_LEN`.
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl KeyRing {
    pub const fn new() -> Self {
        KeyRing {
            words: [const { AtomicU32::new(0) }; RING_LEN],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// A full ring drops the new key.
    pub fn push(&self, key: KeyPress) {
        let head = self.head.load(Relaxed);
        if head.wrapping_sub(self.tail.load(Relaxed)) < RING_LEN {
            self.words[head % RING_LEN].store(key.encode(), Relaxed);
            self.head.store(head.wrapping_add(1), Relaxed);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tail.load(Relaxed) == self.head.load(Relaxed)
    }

    pub fn pop(&self) -> Option<KeyPress> {
        loop {
            let tail = self.tail.load(Relaxed);
            if tail == self.head.load(Relaxed) {
                return None;
            }
            let word = self.words[tail % RING_LEN].load(Relaxed);
            self.tail.store(tail.wrapping_add(1), Relaxed);
            if let Some(key) = KeyPress::decode(word) {
                return Some(key);
            }
        }
    }
}

impl Default for KeyRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Every key press for the desktop, in the order it was typed.  What a key is
/// for can depend on the one before it, so the desktop decides one at a time.
pub static DESKTOP: KeyRing = KeyRing::new();
/// Keys the desktop wants the input method to look at.
pub static COMPOSE: KeyRing = KeyRing::new();
/// What the input method made of them.
pub static COMPOSED: KeyRing = KeyRing::new();

/// Modifier and flight keys that are down now, as `gos_protocol::keys` bits.
pub static HELD: AtomicU16 = AtomicU16::new(0);

/// Where the keyboard goes.  The truth is the `Use` edge of the graph node
/// `input.focus`; this is its copy for the keyboard driver.
static FOCUS: AtomicU8 = AtomicU8::new(FOCUS_SCENE);

pub const FOCUS_SCENE: u8 = 0;
pub const FOCUS_FILES: u8 = 1;
pub const FOCUS_EDITOR: u8 = 2;
pub const FOCUS_SHELL: u8 = 3;
/// A Linux or Windows program.
pub const FOCUS_APP: u8 = 4;

pub fn focus() -> u8 {
    FOCUS.load(Relaxed)
}

/// Called by k-desk when the focus moves.
pub fn mirror_focus(focus: u8) {
    FOCUS.store(focus, Relaxed);
}
