//! The emulated PC: routes port I/O to devices and collects interrupts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::disk::Ata;
use crate::memory::Region;
use crate::pic::Pic;
use crate::pit::Pit;
use crate::ps2::Ps2;
use crate::rtc::Rtc;
use crate::share::Share;
use crate::uart::Uart;
use crate::video::{Mode, Pci, Vbe};

/// What the guest asked for when it was done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    PowerOff,
    Reboot,
}

pub struct Machine {
    pic: Pic,
    pit: Pit,
    ps2: Ps2,
    vbe: Vbe,
    pci: Pci,
    com1: Uart,
    com2: Uart,
    com3: Uart,
    disk: Ata,
    rtc: Rtc,
    share: Share,
    exit: Option<Exit>,
}

impl Machine {
    pub fn new(com1: Uart, com2: Uart, com3: Uart, disk: Ata, share: Share) -> Self {
        Machine {
            pic: Pic::new(),
            pit: Pit::new(Instant::now()),
            ps2: Ps2::new(),
            vbe: Vbe::default(),
            pci: Pci::default(),
            com1,
            com2,
            com3,
            disk,
            rtc: Rtc::default(),
            share,
            exit: None,
        }
    }

    /// Devices that copy straight to and from guest memory need it.
    pub fn connect(&mut self, ram: Arc<Region>) {
        self.share.connect(ram);
    }

    pub fn exit(&self) -> Option<Exit> {
        self.exit
    }

    /// `size` is 1, 2 or 4. Unclaimed ports read as all ones, which drivers
    /// take to mean "no device".
    pub fn io_read(&mut self, port: u16, size: u8) -> u32 {
        let val = match port {
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.read(port) as u32,
            0x60 | 0x64 => self.ps2.read(port, &mut self.pic) as u32,
            0x70 | 0x71 => self.rtc.read(port) as u32,
            0x1CE | 0x1CF => self.vbe.read(port) as u32,
            0x1F0..=0x1F7 | 0x3F6 => self.disk.read(port, size),
            0x2F8..=0x2FF => self.com2.read(port & 7) as u32,
            0x3E8..=0x3EF => self.com3.read(port & 7) as u32,
            0x3F8..=0x3FF => self.com1.read(port & 7) as u32,
            0x5C0..=0x5CB => self.share.read(port),
            0xCF8..=0xCFF => self.pci.read(port, size),
            _ => u32::MAX,
        };
        val & (u32::MAX >> (32 - 8 * size as u32))
    }

    pub fn io_write(&mut self, port: u16, size: u8, val: u32) {
        match port {
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.write(port, val as u8),
            0x40..=0x43 => self.pit.write(port, val as u8, Instant::now()),
            0x64 if val as u8 == 0xFE => self.exit = Some(Exit::Reboot), // pulse the reset line
            0x60 | 0x64 => self.ps2.write(port, val as u8, &mut self.pic),
            0x70 | 0x71 => self.rtc.write(port, val as u8),
            0x1CE | 0x1CF => self.vbe.write(port, val as u16),
            0x1F0..=0x1F7 | 0x3F6 => self.disk.write(port, size, val),
            0x2F8..=0x2FF => self.com2.write(port & 7, val as u8),
            0x3E8..=0x3EF => self.com3.write(port & 7, val as u8),
            0x3F8..=0x3FF => self.com1.write(port & 7, val as u8),
            0x5C0..=0x5CB => self.share.write(port, val),
            // ACPI power management as on a PIIX4: sleep enable, type S5.
            0x604 if val & 0x2000 != 0 => self.exit = Some(Exit::PowerOff),
            0xCF8..=0xCFF => self.pci.write(port, size, val),
            _ => {}
        }
    }

    /// Advance timers, then report whether an interrupt wants the CPU.
    pub fn interrupt_pending(&mut self, now: Instant) -> bool {
        if self.pit.elapsed_edges(now) > 0 {
            self.pic.raise(0);
        }
        self.pic.has_pending()
    }

    pub fn acknowledge(&mut self) -> Option<u8> {
        self.pic.acknowledge()
    }

    pub fn timer_period(&self) -> Duration {
        self.pit.period()
    }

    pub fn mode(&self) -> Option<Mode> {
        self.vbe.mode()
    }

    pub fn key(&mut self, seq: &[u8]) {
        self.ps2.key(seq, &mut self.pic);
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) {
        self.ps2.mouse_move(dx, dy, &mut self.pic);
    }

    /// Positive notches turn the wheel away from the user.
    pub fn mouse_wheel(&mut self, notches: i32) {
        self.ps2.mouse_wheel(notches, &mut self.pic);
    }

    pub fn mouse_buttons(&mut self, buttons: u8) {
        self.ps2.mouse_buttons(buttons, &mut self.pic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine::new(Uart::default(), Uart::default(), Uart::default(), Ata::new(None).unwrap(), Share::default())
    }

    #[test]
    fn the_guest_can_end_itself() {
        let mut m = machine();
        m.io_write(0x64, 1, 0xA8);
        assert_eq!(m.exit(), None);
        m.io_write(0x64, 1, 0xFE);
        assert_eq!(m.exit(), Some(Exit::Reboot));
        let mut m = machine();
        m.io_write(0x604, 2, 0x2000);
        assert_eq!(m.exit(), Some(Exit::PowerOff));
    }

    #[test]
    fn absent_devices_float_high() {
        let mut m = machine();
        assert_eq!(m.io_read(0x1F7, 1), 0xFF, "gos_hal::ata treats this as no disk");
        assert_eq!(m.io_read(0x5C0, 4), u32::MAX, "no shared folder");
        assert_eq!(m.io_read(0x3C9, 1), 0xFF);
        m.io_write(0xCF8, 4, 0x8000_0000 | 3 << 11);
        assert_eq!(m.io_read(0xCFC, 2), 0xFFFF, "no NIC");
    }
}
