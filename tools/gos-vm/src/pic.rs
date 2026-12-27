//! Pair of cascaded 8259A interrupt controllers, edge-triggered.

#[derive(Default)]
struct Chip {
    irr: u8,
    isr: u8,
    imr: u8,
    base: u8,
    /// 0 = operational; otherwise the ICW number expected next.
    init_step: u8,
    needs_icw4: bool,
    single: bool,
    auto_eoi: bool,
    read_isr: bool,
}

impl Chip {
    /// Highest-priority request that is unmasked and outranks everything in
    /// service. Lower line number = higher priority.
    fn pending(&self) -> Option<u8> {
        let ready = self.irr & !self.imr;
        if ready == 0 {
            return None;
        }
        let line = ready.trailing_zeros() as u8;
        let in_service = self.isr.trailing_zeros() as u8; // 8 when idle
        (line < in_service).then_some(line)
    }

    fn acknowledge(&mut self, line: u8) -> u8 {
        self.irr &= !(1 << line);
        if !self.auto_eoi {
            self.isr |= 1 << line;
        }
        self.base.wrapping_add(line)
    }

    fn write_command(&mut self, val: u8) {
        if val & 0x10 != 0 {
            // ICW1 restarts initialisation and clears all state.
            *self = Chip {
                init_step: 2,
                needs_icw4: val & 0x01 != 0,
                single: val & 0x02 != 0,
                ..Chip::default()
            };
        } else if val & 0x08 != 0 {
            // OCW3: choose which register the command port reads back.
            if val & 0x02 != 0 {
                self.read_isr = val & 0x01 != 0;
            }
        } else if val & 0x20 != 0 {
            // OCW2 EOI, specific or not. Rotation is not modelled.
            if val & 0x40 != 0 {
                self.isr &= !(1 << (val & 7));
            } else {
                self.isr &= self.isr.wrapping_sub(1);
            }
        }
    }

    fn write_data(&mut self, val: u8) {
        match self.init_step {
            2 => {
                self.base = val & 0xF8;
                self.init_step = match (self.single, self.needs_icw4) {
                    (false, _) => 3,
                    (true, true) => 4,
                    (true, false) => 0,
                };
            }
            3 => self.init_step = if self.needs_icw4 { 4 } else { 0 },
            4 => {
                self.auto_eoi = val & 0x02 != 0;
                self.init_step = 0;
            }
            _ => self.imr = val,
        }
    }
}

const CASCADE: u8 = 2;

pub struct Pic {
    master: Chip,
    slave: Chip,
}

impl Pic {
    pub fn new() -> Self {
        // Firmware normally leaves everything masked; the guest programs both
        // chips before enabling interrupts.
        let masked = || Chip { imr: 0xFF, ..Chip::default() };
        Pic { master: masked(), slave: masked() }
    }

    /// Rising edge on an IRQ line (0..=15).
    pub fn raise(&mut self, irq: u8) {
        if irq < 8 {
            self.master.irr |= 1 << irq;
        } else {
            self.slave.irr |= 1 << (irq - 8);
        }
    }

    /// The device withdrew its request before it was acknowledged.
    pub fn lower(&mut self, irq: u8) {
        if irq < 8 {
            self.master.irr &= !(1 << irq);
        } else {
            self.slave.irr &= !(1 << (irq - 8));
        }
    }

    fn sync_cascade(&mut self) {
        if self.slave.pending().is_some() {
            self.master.irr |= 1 << CASCADE;
        } else {
            self.master.irr &= !(1 << CASCADE);
        }
    }

    pub fn has_pending(&mut self) -> bool {
        self.sync_cascade();
        self.master.pending().is_some()
    }

    /// INTA cycle: returns the vector to deliver and moves it into service.
    pub fn acknowledge(&mut self) -> Option<u8> {
        self.sync_cascade();
        let line = self.master.pending()?;
        let vector = self.master.acknowledge(line);
        if line != CASCADE {
            return Some(vector);
        }
        let slave_line = self.slave.pending()?;
        Some(self.slave.acknowledge(slave_line))
    }

    pub fn read(&self, port: u16) -> u8 {
        let chip = if port < 0xA0 { &self.master } else { &self.slave };
        match (port & 1, chip.read_isr) {
            (1, _) => chip.imr,
            (_, true) => chip.isr,
            (_, false) => chip.irr,
        }
    }

    pub fn write(&mut self, port: u16, val: u8) {
        let chip = if port < 0xA0 { &mut self.master } else { &mut self.slave };
        if port & 1 == 0 {
            chip.write_command(val);
        } else {
            chip.write_data(val);
        }
    }
}

#[cfg(test)]
pub(crate) fn init_like_gos(pic: &mut Pic) {
    // Same ICW sequence as the pic8259 crate, then k-pic's masks.
    for (port, val) in [
        (0x20, 0x11), (0xA0, 0x11), (0x21, 32), (0xA1, 40),
        (0x21, 4), (0xA1, 2), (0x21, 1), (0xA1, 1),
        (0x21, 0xF8), (0xA1, 0xEF),
    ] {
        pic.write(port, val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic() -> Pic {
        let mut p = Pic::new();
        init_like_gos(&mut p);
        p
    }

    #[test]
    fn init_sets_vectors_and_masks() {
        let mut p = pic();
        assert_eq!((p.read(0x21), p.read(0xA1)), (0xF8, 0xEF));
        p.raise(0);
        assert_eq!(p.acknowledge(), Some(32));
    }

    #[test]
    fn masked_lines_do_not_fire_until_unmasked() {
        let mut p = pic();
        p.raise(4);
        assert!(!p.has_pending());
        p.write(0x21, 0x00);
        assert_eq!(p.acknowledge(), Some(36));
    }

    #[test]
    fn slave_line_goes_through_cascade() {
        let mut p = pic();
        p.raise(12);
        assert_eq!(p.acknowledge(), Some(44));
        assert!(!p.has_pending());
    }

    #[test]
    fn in_service_blocks_until_eoi() {
        let mut p = pic();
        p.raise(1);
        assert_eq!(p.acknowledge(), Some(33));
        p.raise(1);
        assert!(!p.has_pending(), "same line must wait for EOI");
        p.raise(0);
        assert_eq!(p.acknowledge(), Some(32), "higher priority nests");
        p.write(0x20, 0x20);
        assert!(!p.has_pending(), "first EOI retires the timer only");
        p.write(0x20, 0x20);
        assert_eq!(p.acknowledge(), Some(33));
    }

    #[test]
    fn mouse_interrupts_repeat_after_both_eois() {
        let mut p = pic();
        for _ in 0..3 {
            p.raise(12);
            assert_eq!(p.acknowledge(), Some(44));
            p.write(0x20, 0x20);
            p.write(0xA0, 0x20);
        }
    }

    #[test]
    fn repeated_edges_coalesce_and_withdrawn_ones_vanish() {
        let mut p = pic();
        p.raise(0);
        p.raise(0);
        assert_eq!(p.acknowledge(), Some(32));
        p.write(0x20, 0x20);
        assert!(!p.has_pending());
        p.raise(1);
        p.lower(1);
        assert!(!p.has_pending());
    }
}
