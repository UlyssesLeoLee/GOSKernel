//! Linux and Windows programs in a sandbox.
//!
//! The library holds everything about running foreign programs that is not
//! hardware: loading ELF and PE images, the Linux system calls, a Win32 and C
//! runtime API, processes with their pipes and files, and a terminal.  The
//! kernel supplies page tables, the switch to ring 3 and the file graph through
//! [`Space`] and [`Host`]; tests supply plain memory.
//!
//! A program reaches nothing but its own address space and what [`World`]
//! hands it.  It can read files, write below its own home folder, and only as
//! long as [`World::allow_files`] says so.  There is no network.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod cpu;
mod crt;
mod elf;
mod files;
mod format;
mod kernel32;
mod linux;
mod mem;
mod pe;
pub mod sample;
mod screen;
mod seh;
mod signal;
mod win;
mod world;

pub use cpu::{Regs, Trap};
pub use files::{FileError, Host, Stat};
pub use mem::{Memory, Space, EXEC, PAGE, READ, TOP, WRITE};
pub use screen::{Cell, Interrupt, Screen, Terminal, COLORS, COLS, ROWS};
pub use win::function_name;
pub use world::{ProcessInfo, World};

/// Which system a program was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Linux,
    Windows,
}

impl Kind {
    /// Recognise a program by how its file starts.
    pub fn of(start: &[u8]) -> Option<Self> {
        if start.starts_with(b"\x7FELF") {
            Some(Kind::Linux)
        } else if start.starts_with(b"MZ") {
            Some(Kind::Windows)
        } else {
            None
        }
    }
}

/// Split a command line at spaces; quotes keep them.
pub fn words(line: &str) -> alloc::vec::Vec<alloc::string::String> {
    let mut words = alloc::vec::Vec::new();
    let mut word: Option<alloc::string::String> = None;
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ' ') => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}
