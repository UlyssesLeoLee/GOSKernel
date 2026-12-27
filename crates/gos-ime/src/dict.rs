//! Zero-copy view of `pinyin.bin`; layout in `tools/ime/build_data.py`.

use alloc::string::String;
use core::ops::Range;

static DATA: &[u8] = include_bytes!("../data/pinyin.bin");

pub(crate) fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Target of one candidate edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    at: u32,
    pub weight: u16,
}

#[derive(Clone, Copy)]
pub struct Dictionary {
    keys: usize,
    key_start: usize,
    edge_start: usize,
    words: usize,
    weights: usize,
    text: usize,
    chars: usize,
}

impl Dictionary {
    pub fn get() -> Self {
        let [keys, edges, text_len] = [0, 4, 8].map(|at| u32_at(DATA, at) as usize);
        let key_start = 16;
        let edge_start = key_start + 4 * (keys + 1);
        let words = edge_start + 4 * (keys + 1);
        let weights = words + 4 * edges;
        let text = weights + 2 * edges;
        Dictionary { keys, key_start, edge_start, words, weights, text, chars: text + text_len }
    }

    pub fn reading_count(&self) -> usize {
        self.keys
    }

    pub fn reading(&self, i: usize) -> &'static str {
        let at = |i: usize| self.text + u32_at(DATA, self.key_start + 4 * i) as usize;
        core::str::from_utf8(&DATA[at(i)..at(i + 1)]).unwrap_or("")
    }

    /// First reading that is not less than `text`.
    fn lower_bound(&self, text: &str) -> usize {
        let (mut lo, mut hi) = (0, self.keys);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.reading(mid) < text {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    pub fn find(&self, reading: &str) -> Option<usize> {
        let i = self.lower_bound(reading);
        (i < self.keys && self.reading(i) == reading).then_some(i)
    }

    /// Readings that begin with `prefix`.
    pub fn starting_with(&self, prefix: &str) -> Range<usize> {
        let first = self.lower_bound(prefix);
        // Readings are ASCII letters, so '~' sorts after every continuation.
        let mut past = String::from(prefix);
        past.push('~');
        first..self.lower_bound(&past)
    }

    /// Candidate edges of a reading, heaviest first.
    pub fn words(&self, reading: usize) -> impl Iterator<Item = Word> + '_ {
        let at = |i: usize| u32_at(DATA, self.edge_start + 4 * i) as usize;
        (at(reading)..at(reading + 1)).map(|e| Word {
            at: u32_at(DATA, self.words + 4 * e),
            weight: u16_at(DATA, self.weights + 2 * e),
        })
    }

    pub fn push_text(&self, word: Word, out: &mut String) {
        let (first, len) = ((word.at >> 4) as usize, (word.at & 15) as usize);
        out.extend((first..first + len).filter_map(|i| {
            char::from_u32(u32::from(u16_at(DATA, self.chars + 2 * i)))
        }));
    }

    pub fn text(&self, word: Word) -> String {
        let mut out = String::new();
        self.push_text(word, &mut out);
        out
    }
}
