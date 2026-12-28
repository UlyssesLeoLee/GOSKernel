//! Input method engine, after IME1.0's state machine.
//!
//! The dictionary is a graph: a reading (`nihao`) has weighted edges to words.
//! A typed string is a lattice whose edges are readings, and the suggested
//! sentence is its best path.  What the user picks strengthens an edge.
//!
//! Rules kept from IME1.0: outside a composition no key is consumed except the
//! ones that start it; the engine never writes text, it only returns it; a
//! lone Shift tap switches between Chinese and direct input.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod dict;
mod engine;
mod glyph;
mod template;

pub use dict::{Dictionary, Word};
pub use engine::{Candidate, Engine, Key, Outcome, MAX_COMPOSING, PAGE};
pub use glyph::{glyph, Glyph};
pub use template::{templates, Template};
