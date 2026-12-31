#![no_std]
//! Compatibility nodes: Linux and Windows programs as nodes of the graph.
//!
//! `gos-compat` knows what the programs ask for but no kernel.  This crate gives
//! it the machine: address spaces ([`space`]), a way into ring 3 and back
//! ([`cpu`]), time, and the folder that the launcher shares ([`share`]).
//!
//! In the graph, `compat.linux` and `compat.windows` start programs, and every
//! running program is a node with these edges ([`nodes`]):
//!
//! * `program -[Use]-> compat.linux | compat.windows`: the system it sees;
//! * `program -[Call]-> compat.console`: its terminal;
//! * `program -[Mount]-> files.store`: its access to files.  Removing the edge
//!   takes the access away.

extern crate alloc;

pub mod cpu;
pub mod nodes;
pub mod share;
pub mod space;
pub mod time;

pub use nodes::*;
pub use space::PageSpace;

pub type World = gos_compat::World<PageSpace>;
