// PS/2 input path between the interrupt top half and the driver nodes.

use gos_hal::i8042::{accept, ByteRing, KEYBOARD, MOUSE};

const FROM_KEYBOARD: u8 = 0x01;
const FROM_MOUSE: u8 = 0x21;

#[test]
fn bytes_between_two_frames_arrive_in_order_on_the_right_ring() {
    // 30 bytes, interleaved the way the shared controller delivers them.
    for i in 0..15u8 {
        accept(FROM_KEYBOARD, i);
        accept(FROM_MOUSE, 100 + i);
    }
    let keys: Vec<u8> = std::iter::from_fn(|| KEYBOARD.pop()).collect();
    let mouse: Vec<u8> = std::iter::from_fn(|| MOUSE.pop()).collect();
    assert_eq!(keys, (0..15).collect::<Vec<u8>>());
    assert_eq!(mouse, (100..115).collect::<Vec<u8>>());
}

#[test]
fn a_full_ring_keeps_the_oldest_bytes_and_counts_the_loss() {
    let ring = ByteRing::new();
    for i in 0..300 {
        ring.push(i as u8);
    }
    let kept: Vec<u8> = std::iter::from_fn(|| ring.pop()).collect();
    assert_eq!(kept, (0..=255).collect::<Vec<u8>>());
    assert_eq!(ring.dropped(), 44);
    ring.push(7);
    assert_eq!((ring.pop(), ring.is_empty()), (Some(7), true), "usable again after overflow");
}

#[test]
fn producer_and_consumer_can_run_concurrently() {
    static RING: ByteRing = ByteRing::new();
    const COUNT: usize = 100_000;
    let producer = std::thread::spawn(|| {
        for i in 0..COUNT {
            let lost = RING.dropped();
            RING.push(i as u8);
            while RING.dropped() != lost {
                // Full: retry the same byte.
                std::thread::yield_now();
                let again = RING.dropped();
                RING.push(i as u8);
                if RING.dropped() == again {
                    break;
                }
            }
        }
    });
    let mut expected = 0;
    while expected < COUNT {
        if let Some(byte) = RING.pop() {
            assert_eq!(byte, expected as u8, "byte {expected}");
            expected += 1;
        }
    }
    producer.join().unwrap();
}

#[test]
fn mouse_deltas_use_the_ninth_bit() {
    assert_eq!(k_mouse::delta(5, false), 5);
    assert_eq!(k_mouse::delta(0xFB, true), -5);
    assert_eq!(k_mouse::delta(200, false), 200, "fast motion must not reverse");
    assert_eq!(k_mouse::delta(0x01, true), -255);
}
