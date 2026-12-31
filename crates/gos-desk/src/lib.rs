//! The GOS desktop.
//!
//! Everything here works on plain memory: the kernel feeds [`Desk::frame`]
//! input and shows the pixels, and a host test can do the same.  The controls
//! are those of Unity's editor.  What is shown are graphs: the live kernel
//! graph, and the file graph of `gos-files`.
//!
//! The crate never touches the runtime.  Decisions that concern it, such as
//! which node receives the keyboard, are read back by the kernel, which turns
//! them into edges.
#![no_std]

extern crate alloc;

mod apps;
mod camera;
mod canvas;
mod desk;
mod kfont;
mod math;
mod scene;
mod time;
mod ui;

pub use apps::{App, Program};
pub use desk::{Command, Desk, Focus, Info, Input, Request, SystemEdge, SystemNode, CONSOLE_COLS, CONSOLE_ROWS};
pub use time::date_time;

pub const W: usize = 1280;
pub const H: usize = 720;
pub const PIXELS: usize = W * H;
