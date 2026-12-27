//! Thin seam over the host OS's built-in hypervisor API.

use std::sync::Arc;

use crate::loader::Entry;
use crate::memory::Region;

#[cfg(target_os = "linux")]
mod kvm;
#[cfg(target_os = "linux")]
use kvm as platform;

#[cfg(windows)]
mod whpx;
#[cfg(windows)]
use whpx as platform;

#[cfg(all(not(target_arch = "x86_64"), not(test)))]
compile_error!("GOS is an x86_64 kernel: gos-vm needs an x86_64 host");

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("gos-vm supports Windows (WHPX) and Linux (KVM) so far");

pub enum Exit {
    /// Guest waits for `complete_read` with the value.
    IoRead { port: u16, size: u8 },
    IoWrite { port: u16, size: u8, val: u32 },
    Halt,
    /// Nothing to emulate: kicked, or an interrupt can now be delivered.
    Resume,
    /// The guest cannot continue.
    Fatal(String),
}

pub trait Vcpu {
    fn run(&mut self) -> Result<Exit, String>;
    fn complete_read(&mut self, val: u32) -> Result<(), String>;
    /// Whether the guest would accept an external interrupt right now.
    fn can_inject(&mut self) -> bool;
    fn interrupts_enabled(&mut self) -> bool;
    fn inject(&mut self, vector: u8) -> Result<(), String>;
    /// Ask for `Exit::Resume` as soon as `can_inject` becomes true.
    fn request_window(&mut self) -> Result<(), String>;
}

/// Forces a running vCPU back to the host. Callable from any thread.
pub type Kick = Arc<dyn Fn() + Send + Sync>;

/// Must be called on the thread that will run the vCPU. The returned vCPU keeps
/// the memory alive.
pub fn create(regions: Vec<Arc<Region>>, entry: &Entry) -> Result<(Box<dyn Vcpu>, Kick), String> {
    platform::create(regions, entry)
}

// Initial CPU state: 64-bit mode, exactly what a bootloader would leave.
const CR0: u64 = 0x8001_0033; // PG | WP | NE | ET | MP | PE
const CR4: u64 = 0x0000_0620; // PAE | OSFXSR | OSXMMEXCPT
const EFER: u64 = 0x0000_0D00; // LME | LMA | NXE
const RFLAGS: u64 = 0x2;
const CODE_SELECTOR: u16 = 0x08;
const DATA_SELECTOR: u16 = 0x10;
const TASK_SELECTOR: u16 = 0x18;
