//! 16x16 bitmaps for Chinese text; layout in `tools/ime/build_data.py`.

use crate::dict::{u16_at, u32_at};

static DATA: &[u8] = include_bytes!("../data/cjk16.bin");

/// Sixteen rows, leftmost pixel in the top bit.
pub type Glyph = [u16; 16];

pub fn glyph(c: char) -> Option<Glyph> {
    let code = u16::try_from(c as u32).ok()?;
    let n = u32_at(DATA, 0) as usize;
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if u16_at(DATA, 4 + 2 * mid) < code {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == n || u16_at(DATA, 4 + 2 * lo) != code {
        return None;
    }
    let bits = 4 + 2 * n + 32 * lo;
    Some(core::array::from_fn(|r| u16::from_be_bytes([DATA[bits + 2 * r], DATA[bits + 2 * r + 1]])))
}
