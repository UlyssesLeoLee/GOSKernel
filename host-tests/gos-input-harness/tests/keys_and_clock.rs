use gos_hal::keys::KeyRing;
use gos_hal::rtc::decode;
use gos_protocol::keys::{Key, KeyPress, Named, ALT, CTRL, SHIFT};

#[test]
fn key_presses_survive_the_ring_in_order() {
    let ring = KeyRing::new();
    let keys = [
        KeyPress { key: Key::Char('a'), mods: 0 },
        KeyPress { key: Key::Char('图'), mods: SHIFT },
        KeyPress { key: Key::Char('\u{10FFFF}'), mods: CTRL | ALT },
        KeyPress { key: Key::Named(Named::Backspace), mods: CTRL },
        KeyPress { key: Key::Named(Named::ShiftTap), mods: 0 },
    ];
    for _ in 0..100 {
        keys.iter().for_each(|&k| ring.push(k));
        assert!(!ring.is_empty());
        assert!(keys.iter().all(|&k| ring.pop() == Some(k)));
        assert_eq!((ring.pop(), ring.is_empty()), (None, true));
    }
}

#[test]
fn a_full_ring_keeps_the_oldest_keys() {
    let ring = KeyRing::new();
    let key = |i: u32| KeyPress { key: Key::Char(char::from_u32(0x4E00 + i).unwrap()), mods: 0 };
    (0..300).for_each(|i| ring.push(key(i)));
    assert!((0..256).all(|i| ring.pop() == Some(key(i))));
    assert_eq!(ring.pop(), None);
}

#[test]
fn the_clock_reads_every_register_format() {
    const NOON: u64 = 1_798_373_045; // 2026-12-27 12:04:05
    assert_eq!(decode([5, 4, 12, 27, 12, 26], 0x06), Some(NOON), "binary, 24 hours");
    assert_eq!(decode([5, 4, 0x12, 0x27, 0x12, 0x26], 0x02), Some(NOON), "BCD, 24 hours");
    assert_eq!(decode([5, 4, 0x92, 0x27, 0x12, 0x26], 0), Some(NOON), "BCD, 12 pm");
    assert_eq!(decode([5, 4, 0x12, 0x27, 0x12, 0x26], 0), Some(NOON - 43_200), "BCD, 12 am");
    assert_eq!(decode([0, 0, 0, 1, 1, 0], 0x06), Some(946_684_800));
    assert_eq!(decode([0, 0, 0, 29, 2, 24], 0x06), Some(1_709_164_800));
    assert_eq!(decode([0, 0, 0, 1, 3, 24], 0x06), Some(1_709_251_200));
    assert_eq!(decode([0xFF; 6], 0xFF), None, "no clock");
}
