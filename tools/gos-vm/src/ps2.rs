//! i8042 controller with a keyboard (scancode set 1) and a PS/2 wheel mouse.
//!
//! One output buffer is shared by both devices, as on real hardware: a new
//! byte, and its interrupt, only appears after the guest reads the last one.
//! Mouse motion is accumulated here and turned into a packet only when the queue is empty.
//! That bounds pointer lag to one packet however slowly the guest drains.

use std::collections::VecDeque;

use crate::pic::Pic;

const KBD_IRQ: u8 = 1;
const MOUSE_IRQ: u8 = 12;
const MAX_QUEUED_KEYS: usize = 64;

const STATUS_OUTPUT_FULL: u8 = 0x01;
const STATUS_SYSTEM: u8 = 0x04;
const STATUS_AUX: u8 = 0x20;

const CFG_KBD_IRQ: u8 = 0x01;
const CFG_MOUSE_IRQ: u8 = 0x02;
const CFG_MOUSE_OFF: u8 = 0x20;

/// Set 1 make code for the characters `--type` accepts.
pub fn make_code(c: char) -> Option<u8> {
    const ROWS: [(&str, u8); 5] = [
        ("1234567890", 0x02),
        ("qwertyuiop", 0x10),
        ("asdfghjkl", 0x1E),
        ("zxcvbnm", 0x2C),
        (" ", 0x39),
    ];
    ROWS.iter().find_map(|&(row, first)| row.find(c).map(|i| first + i as u8))
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Controller,
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy)]
enum NextData {
    Keyboard,
    WriteConfig,
    ToMouse,
}

pub struct Ps2 {
    config: u8,
    next_data: NextData,
    output: Option<(Source, u8)>,
    last_byte: u8,
    /// Command replies: always delivered ahead of input events.
    replies: VecDeque<(Source, u8)>,
    keys: VecDeque<u8>,
    packet: VecDeque<u8>,
    /// Commands that take a parameter byte swallow it here.
    mouse_param: Option<u8>,
    /// Last three sample rates: 200, 100, 80 is how a driver asks for the wheel.
    rates: [u8; 3],
    wheel_mode: bool,
    kbd_param: bool,
    streaming: bool,
    dx: i32,
    dy: i32,
    wheel: i32,
    buttons: u8,
    /// Button states not yet reported, so a fast click is never lost.
    button_changes: VecDeque<u8>,
}

impl Ps2 {
    pub fn new() -> Self {
        Ps2 {
            // What PC firmware leaves behind: translation on, keyboard IRQ on.
            config: 0x40 | STATUS_SYSTEM | CFG_KBD_IRQ | CFG_MOUSE_OFF,
            next_data: NextData::Keyboard,
            output: None,
            last_byte: 0,
            replies: VecDeque::new(),
            keys: VecDeque::new(),
            packet: VecDeque::new(),
            mouse_param: None,
            rates: [0; 3],
            wheel_mode: false,
            kbd_param: false,
            streaming: false,
            dx: 0,
            dy: 0,
            wheel: 0,
            buttons: 0,
            button_changes: VecDeque::new(),
        }
    }

    /// Queue one complete scancode sequence. Dropped whole when the guest is
    /// too far behind, so a prefix byte never arrives alone.
    pub fn key(&mut self, seq: &[u8], pic: &mut Pic) {
        if self.keys.len() + seq.len() <= MAX_QUEUED_KEYS {
            self.keys.extend(seq);
        }
        self.refill(pic);
    }

    /// Relative motion, positive `dy` = up (PS/2 convention).
    pub fn mouse_move(&mut self, dx: i32, dy: i32, pic: &mut Pic) {
        if self.streaming {
            self.dx = self.dx.saturating_add(dx);
            self.dy = self.dy.saturating_add(dy);
            self.refill(pic);
        }
    }

    /// Notches, positive = away from the user.
    pub fn mouse_wheel(&mut self, notches: i32, pic: &mut Pic) {
        if self.streaming && self.wheel_mode {
            self.wheel = self.wheel.saturating_add(notches);
            self.refill(pic);
        }
    }

    /// Bit 0 = left, 1 = right, 2 = middle.
    pub fn mouse_buttons(&mut self, buttons: u8, pic: &mut Pic) {
        let latest = self.button_changes.back().copied().unwrap_or(self.buttons);
        if self.streaming && buttons != latest {
            self.button_changes.push_back(buttons & 7);
            self.refill(pic);
        }
    }

    pub fn read(&mut self, port: u16, pic: &mut Pic) -> u8 {
        if port == 0x64 {
            let mut status = STATUS_SYSTEM;
            if let Some((source, _)) = self.output {
                status |= STATUS_OUTPUT_FULL;
                if source == Source::Mouse {
                    status |= STATUS_AUX;
                }
            }
            return status;
        }
        if let Some((source, byte)) = self.output.take() {
            self.last_byte = byte;
            // Reading drops the IRQ line. A byte consumed by polling must not
            // leave a stale interrupt latched for later.
            pic.lower(if source == Source::Mouse { MOUSE_IRQ } else { KBD_IRQ });
            self.refill(pic);
        }
        self.last_byte
    }

    pub fn write(&mut self, port: u16, val: u8, pic: &mut Pic) {
        if port == 0x64 {
            self.command(val);
        } else {
            match std::mem::replace(&mut self.next_data, NextData::Keyboard) {
                NextData::WriteConfig => self.config = val,
                NextData::ToMouse => self.mouse_command(val),
                NextData::Keyboard => self.keyboard_command(val),
            }
        }
        self.refill(pic);
    }

    fn command(&mut self, val: u8) {
        match val {
            0x20 => self.replies.push_back((Source::Controller, self.config)),
            0x60 => self.next_data = NextData::WriteConfig,
            0xA7 => self.config |= CFG_MOUSE_OFF,
            0xA8 => self.config &= !CFG_MOUSE_OFF,
            0xA9 | 0xAB => self.replies.push_back((Source::Controller, 0x00)),
            0xAA => self.replies.push_back((Source::Controller, 0x55)),
            0xD4 => self.next_data = NextData::ToMouse,
            _ => {}
        }
    }

    fn mouse_command(&mut self, val: u8) {
        let mut reply = |b| self.replies.push_back((Source::Mouse, b));
        reply(0xFA);
        if let Some(command) = self.mouse_param.take() {
            if command == 0xF3 {
                self.rates = [self.rates[1], self.rates[2], val];
                self.wheel_mode |= self.rates == [200, 100, 80];
            }
            return;
        }
        match val {
            0xF4 => self.streaming = true,
            0xF5 | 0xF6 => self.streaming = false,
            0xFF => {
                reply(0xAA);
                reply(0x00);
                self.streaming = false;
                self.wheel_mode = false;
            }
            0xF2 => reply(if self.wheel_mode { 3 } else { 0 }),
            0xE8 | 0xF3 => self.mouse_param = Some(val),
            _ => {}
        }
    }

    fn keyboard_command(&mut self, val: u8) {
        self.replies.push_back((Source::Keyboard, 0xFA));
        if std::mem::take(&mut self.kbd_param) {
            return;
        }
        match val {
            0xFF => self.replies.push_back((Source::Keyboard, 0xAA)),
            0xED | 0xF0 | 0xF3 => self.kbd_param = true,
            _ => {}
        }
    }

    fn build_packet(&mut self) {
        if self.dx == 0 && self.dy == 0 && self.wheel == 0 && self.button_changes.is_empty() {
            return;
        }
        if let Some(b) = self.button_changes.pop_front() {
            self.buttons = b;
        }
        let dx = self.dx.clamp(-255, 255);
        let dy = self.dy.clamp(-255, 255);
        self.dx -= dx;
        self.dy -= dy;
        let mut head = 0x08 | self.buttons;
        if dx < 0 {
            head |= 0x10;
        }
        if dy < 0 {
            head |= 0x20;
        }
        self.packet.extend([head, dx as u8, dy as u8]);
        if self.wheel_mode {
            let notches = self.wheel.clamp(-7, 7);
            self.wheel -= notches;
            self.packet.push_back(-notches as u8); // positive is towards the user
        }
    }

    fn next_byte(&mut self) -> Option<(Source, u8)> {
        if let Some(r) = self.replies.pop_front() {
            return Some(r);
        }
        // Finish a started packet first, then prefer keys over new motion.
        if self.packet.is_empty() {
            if let Some(k) = self.keys.pop_front() {
                return Some((Source::Keyboard, k));
            }
            if self.config & CFG_MOUSE_OFF == 0 {
                self.build_packet();
            }
        }
        self.packet.pop_front().map(|b| (Source::Mouse, b))
    }

    fn refill(&mut self, pic: &mut Pic) {
        if self.output.is_some() {
            return;
        }
        self.output = self.next_byte();
        match self.output {
            Some((Source::Mouse, _)) if self.config & CFG_MOUSE_IRQ != 0 => pic.raise(MOUSE_IRQ),
            Some((Source::Controller | Source::Keyboard, _)) if self.config & CFG_KBD_IRQ != 0 => {
                pic.raise(KBD_IRQ)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pic::init_like_gos;

    /// Replays k_mouse::init_ps2_mouse, including its status polling.
    fn booted() -> (Ps2, Pic) {
        let (mut k, mut p) = (Ps2::new(), Pic::new());
        init_like_gos(&mut p);
        let read = |k: &mut Ps2, p: &mut Pic| {
            assert_eq!(k.read(0x64, p) & 1, 1, "reply must be ready");
            k.read(0x60, p)
        };
        k.write(0x64, 0xA8, &mut p);
        k.write(0x64, 0x20, &mut p);
        let status = read(&mut k, &mut p) | 0x02;
        k.write(0x64, 0x60, &mut p);
        k.write(0x60, status, &mut p);
        for cmd in [0xF6, 0xF3, 200, 0xF3, 100, 0xF3, 80, 0xF2, 0xF3, 100, 0xF4] {
            k.write(0x64, 0xD4, &mut p);
            k.write(0x60, cmd, &mut p);
            assert_eq!(read(&mut k, &mut p), 0xFA);
            if cmd == 0xF2 {
                assert_eq!(read(&mut k, &mut p), 3, "has a wheel");
            }
        }
        (k, p)
    }

    /// What the guest sees: take the interrupt, EOI, read one byte.
    fn service(k: &mut Ps2, p: &mut Pic) -> Option<(u8, u8)> {
        let vector = p.acknowledge()?;
        p.write(0x20, 0x20);
        if vector >= 40 {
            p.write(0xA0, 0x20);
        }
        Some((vector, k.read(0x60, p)))
    }

    #[test]
    fn init_leaves_no_stale_interrupt() {
        let (_, mut p) = booted();
        assert!(!p.has_pending());
    }

    #[test]
    fn keys_arrive_in_order_one_interrupt_each() {
        let (mut k, mut p) = booted();
        k.key(&[0x1E], &mut p);
        k.key(&[0x9E], &mut p);
        k.key(&[0xE0, 0x48], &mut p);
        let got: Vec<_> = std::iter::from_fn(|| service(&mut k, &mut p)).collect();
        assert_eq!(got, [(33, 0x1E), (33, 0x9E), (33, 0xE0), (33, 0x48)]);
    }

    #[test]
    fn motion_coalesces_while_guest_is_slow() {
        let (mut k, mut p) = booted();
        for _ in 0..100 {
            k.mouse_move(1, -1, &mut p);
        }
        let got: Vec<_> = std::iter::from_fn(|| service(&mut k, &mut p)).collect();
        assert_eq!(got.len(), 8, "first event plus one merged packet");
        assert!(got.iter().all(|&(v, _)| v == 44));
        assert_eq!([got[4].1, got[5].1, got[6].1, got[7].1], [0x28, 99, (-99i8) as u8, 0]);
    }

    #[test]
    fn wheel_notches_arrive_in_the_fourth_byte() {
        let (mut k, mut p) = booted();
        k.mouse_wheel(9, &mut p);
        k.mouse_wheel(-1, &mut p);
        let bytes: Vec<u8> =
            std::iter::from_fn(|| service(&mut k, &mut p)).map(|(_, b)| b).collect();
        assert_eq!(bytes, [8, 0, 0, (-7i8) as u8, 8, 0, 0, (-1i8) as u8]);
    }

    #[test]
    fn large_motion_is_split_without_loss() {
        let (mut k, mut p) = booted();
        k.mouse_move(-600, 0, &mut p);
        let bytes: Vec<u8> =
            std::iter::from_fn(|| service(&mut k, &mut p)).map(|(_, b)| b).collect();
        let total: i32 = bytes
            .chunks(4)
            .map(|c| c[1] as i32 - if c[0] & 0x10 != 0 { 256 } else { 0 })
            .sum();
        assert_eq!(total, -600);
        assert!(bytes.chunks(4).all(|c| c[0] & 0x08 != 0));
    }

    #[test]
    fn fast_click_is_not_lost_and_keys_do_not_split_packets() {
        let (mut k, mut p) = booted();
        k.mouse_buttons(1, &mut p);
        k.mouse_buttons(0, &mut p);
        k.key(&[0x1E], &mut p);
        let got: Vec<_> = std::iter::from_fn(|| service(&mut k, &mut p)).collect();
        let expect =
            [(44, 0x09), (44, 0), (44, 0), (44, 0), (33, 0x1E), (44, 0x08), (44, 0), (44, 0), (44, 0)];
        assert_eq!(got, expect);
    }

    #[test]
    fn key_overflow_drops_whole_sequences() {
        let (mut k, mut p) = booted();
        for _ in 0..100 {
            k.key(&[0xE0, 0x48], &mut p);
        }
        let bytes: Vec<u8> =
            std::iter::from_fn(|| service(&mut k, &mut p)).map(|(_, b)| b).collect();
        assert!(bytes.len() <= MAX_QUEUED_KEYS + 1);
        assert!(bytes.chunks(2).all(|c| c == [0xE0, 0x48]));
    }
}
