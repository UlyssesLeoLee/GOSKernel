// ── Main processing ───────────────────────────────────────────────────────────
// Responsibility: run the composition the input belongs to.  Returns the text
// for the shell; the desktop's text goes into a ring of its own.

use alloc::string::String;
use core::sync::atomic::Ordering::Relaxed;

use gos_hal::keys::{COMPOSE, COMPOSED};
use gos_ime::{Engine, Key};
use gos_protocol::keys::{self, KeyPress, Named};
use gos_protocol::IME_MODE_ZH_PINYIN;

use super::pre::Input;
use super::{with_service, Service, ANSWERED, COMPOSES};

pub fn process(input: Input) -> String {
    let desktop = matches!(input, Input::DesktopKeys | Input::DesktopToggle | Input::DesktopCancel);
    let text = with_service(|service| match input {
        Input::ModeControl { val } => {
            service.shell.set_chinese(val == IME_MODE_ZH_PINYIN);
            String::new()
        }
        Input::Key { byte } => shell_byte(&mut service.shell, byte),
        Input::DesktopToggle => {
            let on = !service.desktop.chinese();
            service.desktop.set_chinese(on);
            COMPOSES.store(on, Relaxed);
            String::new()
        }
        Input::DesktopCancel => {
            service.desktop.clear();
            String::new()
        }
        Input::DesktopKeys => {
            while let Some(press) = COMPOSE.pop() {
                desktop_key(service, press);
            }
            String::new()
        }
    });
    if desktop {
        ANSWERED.fetch_add(1, Relaxed);
    }
    text
}

/// The shell shows the letters itself and takes any choice as the end of the
/// composition, so the rest is converted along with it.
fn shell_byte(engine: &mut Engine, byte: u8) -> String {
    if !engine.chinese() {
        return char::from(byte).into();
    }
    let key = match byte {
        0x08 | 0x7F => Key::Backspace,
        0x1B | 0x03 => Key::Escape,
        b'\n' | b'\r' => Key::Char(' '),
        _ => Key::Char(byte.to_ascii_lowercase().into()),
    };
    let mut text = engine.key(key).commit;
    if !matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | 0x08 | 0x7F) {
        for _ in 0..8 {
            text += &engine.key(Key::Char(' ')).commit;
            if !engine.is_composing() {
                break;
            }
        }
        engine.clear();
    }
    text
}

fn desktop_key(service: &mut Service, press: KeyPress) {
    let engine = &mut service.desktop;
    let key = match press.key {
        keys::Key::Char(c) => Some(Key::Char(c)),
        keys::Key::Named(name) => match name {
            Named::Backspace => Some(Key::Backspace),
            Named::Enter => Some(Key::Enter),
            Named::Escape => Some(Key::Escape),
            Named::Up => Some(Key::Up),
            Named::Down => Some(Key::Down),
            Named::PageUp => Some(Key::PageUp),
            Named::PageDown => Some(Key::PageDown),
            _ => None,
        },
    };
    let command = press.mods & (keys::CTRL | keys::ALT) != 0;
    let outcome = key.filter(|_| !command).map(|k| engine.key(k)).unwrap_or_default();
    for c in outcome.commit.chars() {
        COMPOSED.push(KeyPress { key: keys::Key::Char(c), mods: 0 });
    }
    service.learned.extend(outcome.learned);
    if !outcome.consumed {
        COMPOSED.push(press);
    }
}
