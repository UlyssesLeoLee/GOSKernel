// ── Main processing ───────────────────────────────────────────────────────────
// Responsibility: feed the raw scancode through the PS/2 keyboard state machine
// and decide which node the key is for.

use core::sync::atomic::Ordering::Relaxed;

use gos_hal::keys::{self as desk_keys, FOCUS_SHELL};
use gos_protocol::keys::{self, Key, KeyPress, Named};
use gos_protocol::{INPUT_KEY_DOWN, INPUT_KEY_PAGE_DOWN, INPUT_KEY_PAGE_UP, INPUT_KEY_UP};
use pc_keyboard::{layouts, DecodedKey, KeyCode, KeyState, Keyboard, ScancodeSet1};

/// The decoded output produced from a scancode.
pub enum Output {
    /// Single-byte ASCII or control code for the shell, via the route table.
    Ascii(u8),
    /// Multi-byte UTF-8 sequence for the shell (exotic layouts).
    Utf8([u8; 4], usize),
    /// A key for the desktop.
    Desktop(KeyPress),
}

/// A Shift press that so far is nothing but that.
pub struct Tap {
    code: KeyCode,
    tick: u64,
}

/// Longest Shift press that still counts as a tap, in 120 Hz ticks.
const TAP_TICKS: u64 = 36;

/// Decode `input.scancode` through the PS/2 keyboard state machine.
/// Returns `None` if there is nothing to route (prefix bytes, releases, modifiers).
pub fn process(
    keyboard: &mut Keyboard<layouts::Us104Key, ScancodeSet1>,
    tap: &mut Option<Tap>,
    input: &super::pre::Input,
) -> Option<Output> {
    let Ok(Some(mut event)) = keyboard.add_byte(input.scancode) else {
        return None;
    };
    // The library names this key as on ISO boards; the US layout then ignores it.
    if event.code == KeyCode::Oem7 {
        event.code = KeyCode::Oem5;
    }
    let code = event.code;
    let down = event.state != KeyState::Up;
    let held = track(code, down);
    let decoded = keyboard.process_keyevent(event);

    // While the desktop still has keys to read, later ones line up behind them.
    let shell = desk_keys::focus() == FOCUS_SHELL && desk_keys::DESKTOP.is_empty();
    if matches!(code, KeyCode::LShift | KeyCode::RShift) {
        let now = gos_runtime::pit_tick_count();
        if down {
            // Typematic repeats keep the first press's time.
            if !tap.as_ref().is_some_and(|t| t.code == code) {
                *tap = Some(Tap { code, tick: now });
            }
            return None;
        }
        let tapped = tap.take().is_some_and(|t| t.code == code && now.wrapping_sub(t.tick) <= TAP_TICKS);
        return (tapped && !shell).then_some(Output::Desktop(KeyPress { key: Key::Named(Named::ShiftTap), mods: 0 }));
    }
    if down {
        *tap = None;
    }

    let decoded = decoded?;
    let press = KeyPress { key: key(code, decoded, held)?, mods: held & (keys::SHIFT | keys::CTRL | keys::ALT) };
    // Escape and the key above Tab leave the console, so the desktop gets them.
    let leaves = matches!(press.key, Key::Named(Named::Escape) | Key::Char('`'));
    if !shell || leaves {
        return Some(Output::Desktop(press));
    }
    shell_bytes(code, decoded)
}

/// Keep the held-keys word current; returns it.
fn track(code: KeyCode, down: bool) -> u16 {
    let bit = match code {
        KeyCode::LShift | KeyCode::RShift => keys::SHIFT,
        KeyCode::LControl | KeyCode::RControl => keys::CTRL,
        KeyCode::LAlt | KeyCode::RAltGr => keys::ALT,
        KeyCode::W => keys::HELD_W,
        KeyCode::A => keys::HELD_A,
        KeyCode::S => keys::HELD_S,
        KeyCode::D => keys::HELD_D,
        KeyCode::Q => keys::HELD_Q,
        KeyCode::E => keys::HELD_E,
        _ => 0,
    };
    if down {
        desk_keys::HELD.fetch_or(bit, Relaxed) | bit
    } else {
        desk_keys::HELD.fetch_and(!bit, Relaxed) & !bit
    }
}

fn key(code: KeyCode, decoded: DecodedKey, held: u16) -> Option<Key> {
    let named = match code {
        KeyCode::Backspace => Named::Backspace,
        KeyCode::Return | KeyCode::NumpadEnter => Named::Enter,
        KeyCode::Escape => Named::Escape,
        KeyCode::Tab => Named::Tab,
        KeyCode::Delete => Named::Delete,
        _ => match decoded {
            // Ctrl turns letters into codes 1 to 26.
            DecodedKey::Unicode(c @ '\u{1}'..='\u{1a}') if held & keys::CTRL != 0 => {
                return Some(Key::Char((c as u8 - 1 + b'a') as char));
            }
            DecodedKey::Unicode('\u{7f}') => Named::Delete, // keypad, Num Lock off
            DecodedKey::Unicode(c) => return (!c.is_control()).then_some(Key::Char(c)),
            DecodedKey::RawKey(raw) => match raw {
                KeyCode::ArrowUp => Named::Up,
                KeyCode::ArrowDown => Named::Down,
                KeyCode::ArrowLeft => Named::Left,
                KeyCode::ArrowRight => Named::Right,
                KeyCode::Home => Named::Home,
                KeyCode::End => Named::End,
                KeyCode::PageUp => Named::PageUp,
                KeyCode::PageDown => Named::PageDown,
                KeyCode::F1 => Named::F1,
                KeyCode::F2 => Named::F2,
                KeyCode::F3 => Named::F3,
                KeyCode::F4 => Named::F4,
                KeyCode::F5 => Named::F5,
                KeyCode::F6 => Named::F6,
                KeyCode::F7 => Named::F7,
                KeyCode::F8 => Named::F8,
                KeyCode::F9 => Named::F9,
                KeyCode::F10 => Named::F10,
                KeyCode::F11 => Named::F11,
                KeyCode::F12 => Named::F12,
                _ => return None,
            },
        },
    };
    Some(Key::Named(named))
}

fn shell_bytes(code: KeyCode, decoded: DecodedKey) -> Option<Output> {
    match decoded {
        DecodedKey::Unicode(c) => {
            let mut bytes = [0; 4];
            match c.encode_utf8(&mut bytes).len() {
                1 => Some(Output::Ascii(bytes[0])),
                n => Some(Output::Utf8(bytes, n)),
            }
        }
        DecodedKey::RawKey(_) => match code {
            KeyCode::ArrowUp => Some(Output::Ascii(INPUT_KEY_UP)),
            KeyCode::ArrowDown => Some(Output::Ascii(INPUT_KEY_DOWN)),
            KeyCode::PageUp => Some(Output::Ascii(INPUT_KEY_PAGE_UP)),
            KeyCode::PageDown => Some(Output::Ascii(INPUT_KEY_PAGE_DOWN)),
            _ => None,
        },
    }
}
