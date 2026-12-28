//! Decoded key presses, as the keyboard driver hands them to the desktop.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Named {
    Backspace,
    Enter,
    Escape,
    Tab,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    /// Shift pressed and released on its own.
    ShiftTap,
}

const NAMED: [Named; 26] = {
    use Named::*;
    [
        Backspace, Enter, Escape, Tab, Delete, Up, Down, Left, Right, Home, End, PageUp, PageDown, F1, F2, F3, F4, F5,
        F6, F7, F8, F9, F10, F11, F12, ShiftTap,
    ]
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Named(Named),
}

/// Bits of [`KeyPress::mods`] and of the held-keys word.
pub const SHIFT: u16 = 1 << 0;
pub const CTRL: u16 = 1 << 1;
pub const ALT: u16 = 1 << 2;
/// Held-keys word only: the keys that fly the scene camera.
pub const HELD_W: u16 = 1 << 3;
pub const HELD_A: u16 = 1 << 4;
pub const HELD_S: u16 = 1 << 5;
pub const HELD_D: u16 = 1 << 6;
pub const HELD_Q: u16 = 1 << 7;
pub const HELD_E: u16 = 1 << 8;

/// With Ctrl held, `key` is the plain letter, not a control code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: u16,
}

const FIRST_NAMED: u32 = 0x11_0000;

impl KeyPress {
    pub fn has(self, mods: u16) -> bool {
        self.mods & mods == mods
    }

    pub fn encode(self) -> u32 {
        let code = match self.key {
            Key::Char(c) => c as u32,
            Key::Named(n) => FIRST_NAMED + n as u32,
        };
        code | u32::from(self.mods & 7) << 24
    }

    pub fn decode(word: u32) -> Option<Self> {
        let code = word & 0xFF_FFFF;
        let key = match char::from_u32(code) {
            Some(c) => Key::Char(c),
            None => Key::Named(*NAMED.get(code.checked_sub(FIRST_NAMED)? as usize)?),
        };
        Some(KeyPress { key, mods: (word >> 24) as u16 & 7 })
    }
}
