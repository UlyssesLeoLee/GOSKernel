//! Text editing core, after IDE1.0's `editcore`.
//!
//! As there, every edit is one replace operation that carries what it removed
//! and what it inserted, so undo and redo are the same operation run backwards
//! and forwards.  Positions count characters, never bytes.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod buffer;
mod highlight;

pub use buffer::{Buffer, Motion, Pos};
pub use highlight::{Language, Token};

/// Columns a character takes in a fixed-width view: two for Chinese.
pub fn width(c: char) -> usize {
    match c as u32 {
        0..=0x7F => 1,
        0xFF61..=0xFF9F => 1,
        _ => 2,
    }
}
