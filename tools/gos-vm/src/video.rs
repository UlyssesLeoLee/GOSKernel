//! Bochs-VBE display adapter behind a minimal PCI configuration space.

/// Guest-physical address of the linear framebuffer. Backed by plain guest
/// memory, so pixel writes never leave the guest.
pub const VRAM_BASE: u64 = 0xE000_0000;
pub const VRAM_SIZE: usize = 16 << 20;

const VBE_ID: u16 = 0xB0C5;
const REG_XRES: usize = 1;
const REG_YRES: usize = 2;
const REG_BPP: usize = 3;
const REG_ENABLE: usize = 4;
const REG_VIRT_WIDTH: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: usize,
    pub height: usize,
    /// Pixels per scanline in VRAM.
    pub stride: usize,
}

#[derive(Default)]
pub struct Vbe {
    index: u16,
    regs: [u16; 10],
}

impl Vbe {
    pub fn read(&self, port: u16) -> u16 {
        match (port, self.index) {
            (0x1CE, i) => i,
            (_, 0) => VBE_ID,
            (_, i) => self.regs.get(i as usize).copied().unwrap_or(0),
        }
    }

    pub fn write(&mut self, port: u16, val: u16) {
        if port == 0x1CE {
            self.index = val;
        } else if self.index != 0 {
            if let Some(r) = self.regs.get_mut(self.index as usize) {
                *r = val;
            }
        }
    }

    /// The active 32-bpp mode, if it is enabled and fits in VRAM.
    pub fn mode(&self) -> Option<Mode> {
        let r = &self.regs;
        let (width, height) = (r[REG_XRES] as usize, r[REG_YRES] as usize);
        let stride = width.max(r[REG_VIRT_WIDTH] as usize);
        let ok = r[REG_ENABLE] & 1 != 0
            && r[REG_BPP] == 32
            && width > 0
            && height > 0
            && stride * height * 4 <= VRAM_SIZE;
        ok.then_some(Mode { width, height, stride })
    }
}

/// Bus 0 with a host bridge (slot 0) and the display adapter (slot 2).
#[derive(Default)]
pub struct Pci {
    address: u32,
    /// Guest wrote all-ones to BAR0 to learn its size.
    sizing_bar0: bool,
}

const DISPLAY_BAR0: u32 = (0x80 << 24) | (2 << 11) | 0x10;

impl Pci {
    fn register(&self, addr: u32) -> u32 {
        if addr & 0x8000_0000 == 0 {
            return u32::MAX;
        }
        let bus_slot_func = (addr >> 8) & 0xFFFF;
        match (bus_slot_func, addr & 0xFC) {
            (0x0000, 0x00) => 0x1237_8086,
            (0x0000, 0x08) => 0x0600_0000,
            (0x0010, 0x00) => 0x1111_1234,
            (0x0010, 0x04) => 0x0000_0003, // I/O and memory decoding on
            (0x0010, 0x08) => 0x0300_0002,
            (0x0010, 0x10) if self.sizing_bar0 => !(VRAM_SIZE as u32 - 1) | 0x8,
            (0x0010, 0x10) => VRAM_BASE as u32 | 0x8, // prefetchable
            (0x0000 | 0x0010, _) => 0,
            _ => u32::MAX,
        }
    }

    pub fn read(&self, port: u16, size: u8) -> u32 {
        if port == 0xCF8 && size == 4 {
            return self.address;
        }
        if port < 0xCFC {
            return u32::MAX;
        }
        self.register(self.address) >> ((port & 3) * 8)
    }

    pub fn write(&mut self, port: u16, size: u8, val: u32) {
        if port == 0xCF8 && size == 4 {
            self.address = val;
        } else if port == 0xCFC && self.address & !3 == DISPLAY_BAR0 {
            // The BAR is fixed: only the size probe is honoured.
            self.sizing_bar0 = val == u32::MAX;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_discoverable_the_way_the_kernel_looks() {
        let mut pci = Pci::default();
        let mut read = |slot: u32, off: u32| {
            pci.write(0xCF8, 4, 0x8000_0000 | slot << 11 | off);
            pci.read(0xCFC, 4)
        };
        // fbtest::find_vga_lfb: first slot whose class code is 0x03.
        let slot = (0..32)
            .find(|&s| read(s, 0) & 0xFFFF != 0xFFFF && read(s, 8) >> 24 == 3)
            .unwrap();
        assert_eq!(read(slot, 0), 0x1111_1234); // k_fb's vendor/device match
        let bar = read(slot, 0x10);
        assert_eq!((bar >> 1) & 3, 0, "32-bit BAR");
        assert_eq!((bar & !0xF) as u64, VRAM_BASE);
        assert_eq!(read(3, 0), u32::MAX);
    }

    #[test]
    fn bar_sizing_reports_vram_size() {
        let mut pci = Pci::default();
        pci.write(0xCF8, 4, DISPLAY_BAR0);
        pci.write(0xCFC, 4, u32::MAX);
        assert_eq!((!(pci.read(0xCFC, 4) & !0xF)).wrapping_add(1) as usize, VRAM_SIZE);
        pci.write(0xCFC, 4, VRAM_BASE as u32);
        assert_eq!((pci.read(0xCFC, 4) & !0xF) as u64, VRAM_BASE);
    }

    #[test]
    fn mode_needs_enable_and_must_fit() {
        let mut v = Vbe::default();
        let mut set = |i, x| {
            v.write(0x1CE, i);
            v.write(0x1CF, x);
            v.mode()
        };
        set(1, 1920);
        set(2, 1080);
        assert_eq!(set(3, 32), None);
        let full_hd = Mode { width: 1920, height: 1080, stride: 1920 };
        assert_eq!(set(4, 0x41), Some(full_hd));
        assert_eq!(set(2, 4000), None);
    }
}
