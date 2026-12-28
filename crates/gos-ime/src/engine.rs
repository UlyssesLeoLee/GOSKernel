use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::dict::Dictionary;

/// Candidates shown at once; keys 1-9 pick from them.
pub const PAGE: usize = 9;
pub const MAX_COMPOSING: usize = 48;
const MAX_CANDIDATES: usize = 90;
/// Longest reading in the dictionary that is worth trying in one step.
const MAX_READING: usize = 40;
/// Charged per word in a sentence, so that few long words beat many short ones.
const WORD_COST: i32 = 9_000;
/// Added per time the user picked a word, up to `MAX_BOOST` times.
const BOOST: i32 = 3_000;
const MAX_BOOST: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    /// How many typed letters it stands for.
    pub letters: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// `false`: the key is the application's.
    pub consumed: bool,
    /// Text to insert.
    pub commit: String,
    /// The reading and word of a choice worth remembering.
    pub learned: Option<(String, String)>,
}

impl Outcome {
    fn eaten() -> Self {
        Outcome { consumed: true, ..Default::default() }
    }

    fn text(commit: String) -> Self {
        Outcome { consumed: true, commit, learned: None }
    }
}

#[derive(Default)]
pub struct Engine {
    chinese: bool,
    composing: String,
    /// Words already chosen for the front of the composition, and their reading.
    chosen: String,
    chosen_reading: String,
    candidates: Vec<Candidate>,
    selected: usize,
    /// Closing quotes come after opening ones.
    quote_open: bool,
    learned: BTreeMap<String, BTreeMap<String, u32>>,
}

impl Engine {
    pub fn chinese(&self) -> bool {
        self.chinese
    }

    /// Switching drops an unfinished composition.
    pub fn set_chinese(&mut self, on: bool) {
        self.chinese = on;
        self.clear();
    }

    pub fn is_composing(&self) -> bool {
        !self.composing.is_empty()
    }

    /// Chosen words followed by the letters still open.
    pub fn preedit(&self) -> (&str, &str) {
        (&self.chosen, &self.composing)
    }

    pub fn page(&self) -> &[Candidate] {
        let start = self.selected / PAGE * PAGE;
        &self.candidates[start..(start + PAGE).min(self.candidates.len())]
    }

    /// Index of the highlighted candidate within [`Engine::page`].
    pub fn highlighted(&self) -> usize {
        self.selected % PAGE
    }

    /// Current page and page count.
    pub fn pages(&self) -> (usize, usize) {
        (self.selected / PAGE, self.candidates.len().div_ceil(PAGE))
    }

    /// Set the weight of a learned edge.
    pub fn teach(&mut self, reading: &str, word: &str, weight: u32) {
        self.learned.entry(reading.into()).or_default().insert(word.into(), weight);
    }

    pub fn clear(&mut self) {
        self.composing.clear();
        self.chosen.clear();
        self.chosen_reading.clear();
        self.candidates.clear();
        self.selected = 0;
    }

    /// Would [`Engine::key`] consume this key?
    pub fn wants(&self, key: Key) -> bool {
        self.is_composing()
            || (self.chinese
                && match key {
                    Key::Char(c) => c.is_ascii_lowercase() || is_mapped(c),
                    _ => false,
                })
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        if !self.wants(key) {
            return Outcome::default();
        }
        if !self.is_composing() {
            return match key {
                Key::Char(c) if c.is_ascii_lowercase() => self.letter(c),
                Key::Char(c) => Outcome::text(self.punctuation(c).into()),
                _ => Outcome::default(),
            };
        }
        match key {
            Key::Char(c) if c.is_ascii_alphabetic() || c == '\'' => self.letter(c.to_ascii_lowercase()),
            Key::Char(' ') => self.choose(self.selected),
            Key::Char(c @ '1'..='9') => {
                let index = self.selected / PAGE * PAGE + (c as usize - '1' as usize);
                if index < self.candidates.len() {
                    self.choose(index)
                } else {
                    Outcome::eaten()
                }
            }
            Key::Char('-') | Key::PageUp => self.turn(self.selected as isize / PAGE as isize - 1),
            Key::Char('=') | Key::PageDown => self.turn(self.selected as isize / PAGE as isize + 1),
            Key::Up => self.select(self.selected as isize - 1),
            Key::Down => self.select(self.selected as isize + 1),
            Key::Char(c) => {
                // Anything else ends the composition with the best reading of it.
                let mut out = self.choose(self.selected);
                while self.is_composing() {
                    out.commit = self.choose(0).commit;
                }
                match self.punctuation(c) {
                    "" => out.commit.push(c),
                    mark => out.commit.push_str(mark),
                }
                out
            }
            Key::Backspace => {
                self.composing.pop();
                if self.composing.is_empty() && !self.chosen.is_empty() {
                    // Reopen what had been chosen rather than losing it.
                    self.composing = core::mem::take(&mut self.chosen_reading);
                    self.chosen.clear();
                }
                self.refresh();
                Outcome::eaten()
            }
            Key::Enter => {
                let text = core::mem::take(&mut self.chosen) + &self.composing;
                self.clear();
                Outcome::text(text)
            }
            Key::Escape => {
                self.clear();
                Outcome::eaten()
            }
        }
    }

    fn letter(&mut self, c: char) -> Outcome {
        if self.composing.len() < MAX_COMPOSING {
            self.composing.push(c);
            self.refresh();
        }
        Outcome::eaten()
    }

    fn select(&mut self, index: isize) -> Outcome {
        self.selected = index.clamp(0, self.candidates.len().max(1) as isize - 1) as usize;
        Outcome::eaten()
    }

    fn turn(&mut self, page: isize) -> Outcome {
        if page >= 0 && (page as usize) < self.pages().1 {
            self.selected = page as usize * PAGE;
        }
        Outcome::eaten()
    }

    /// Take a candidate; commit once no letters are left.
    fn choose(&mut self, index: usize) -> Outcome {
        let candidate = self.candidates.get(index).cloned().unwrap_or_else(|| Candidate {
            text: self.composing.clone(),
            letters: self.composing.len(),
        });
        let rest = self.composing.split_off(candidate.letters);
        self.chosen_reading.extend(self.composing.chars().filter(|&c| c != '\''));
        self.chosen.push_str(&candidate.text);
        self.composing = rest;
        if self.is_composing() {
            self.refresh();
            return Outcome::eaten();
        }
        let (word, reading) = (core::mem::take(&mut self.chosen), core::mem::take(&mut self.chosen_reading));
        self.clear();
        let chinese = word.chars().all(|c| !c.is_ascii());
        let learned = (chinese && word.chars().count() <= 8).then(|| {
            let weight = self.learned.entry(reading.clone()).or_default().entry(word.clone()).or_insert(0);
            *weight += 1;
            (reading, word.clone())
        });
        Outcome { consumed: true, commit: word, learned }
    }

    fn boost(&self, reading: &str, word: &str) -> i32 {
        let times = self.learned.get(reading).and_then(|w| w.get(word)).copied().unwrap_or(0);
        times.min(MAX_BOOST) as i32 * BOOST
    }

    fn refresh(&mut self) {
        self.selected = 0;
        self.candidates = self.suggest();
    }

    fn suggest(&self) -> Vec<Candidate> {
        let typed = self.composing.trim_end_matches('\'');
        let mut out: Vec<Candidate> = Vec::new();
        let mut push = |text: String, letters: usize| {
            if out.len() < MAX_CANDIDATES && !out.iter().any(|c| c.text == text) {
                out.push(Candidate { text, letters });
            }
        };
        if typed.is_empty() {
            return out;
        }
        let dict = Dictionary::get();
        let whole = self.composing.len();
        // Words whose reading is exactly what was typed.
        for (_, text) in self.ranked(typed) {
            push(text, whole);
        }
        // The best sentence.
        if let Some(text) = self.sentence(typed) {
            push(text, whole);
        }
        // Words that the typed letters begin.
        if typed.len() >= 2 && !typed.contains('\'') {
            let mut longer = Vec::new();
            for reading in dict.starting_with(typed).take(400) {
                longer.extend(dict.words(reading).take(1));
            }
            longer.sort_by_key(|w| core::cmp::Reverse(w.weight));
            for word in longer.into_iter().take(4) {
                push(dict.text(word), whole);
            }
        }
        // Words for the first part, leaving the rest to compose.
        for end in (1..typed.len()).rev() {
            for (_, text) in self.ranked(&typed[..end]) {
                push(text, end);
            }
        }
        out
    }

    /// Words for a reading, best first, learned ones included.
    fn ranked(&self, typed: &str) -> Vec<(i32, String)> {
        let joined: String;
        let reading = if typed.contains('\'') {
            joined = typed.chars().filter(|&c| c != '\'').collect();
            &joined
        } else {
            typed
        };
        // `xi'an` asks for two syllables, so single characters are out.
        let shortest = 1 + typed.matches('\'').count();
        let dict = Dictionary::get();
        let mut out: Vec<(i32, String)> = Vec::new();
        for word in dict.find(reading).into_iter().flat_map(|r| dict.words(r)) {
            let text = dict.text(word);
            if text.chars().count() >= shortest {
                out.push((i32::from(word.weight) + self.boost(reading, &text), text));
            }
        }
        for (text, &times) in self.learned.get(reading).into_iter().flatten() {
            if !out.iter().any(|(_, t)| t == text) {
                out.push((times.min(MAX_BOOST) as i32 * BOOST, text.clone()));
            }
        }
        out.sort_by_key(|(weight, _)| core::cmp::Reverse(*weight));
        out
    }

    /// Best path through the lattice of readings covering all of `typed`.
    fn sentence(&self, typed: &str) -> Option<String> {
        let n = typed.len();
        // best[i]: score of reaching position i, where from, and by which word.
        let mut best: Vec<Option<(i32, usize, String)>> = vec![None; n + 1];
        best[0] = Some((0, 0, String::new()));
        for start in 0..n {
            let Some((score, ..)) = best[start] else { continue };
            if typed.as_bytes()[start] == b'\'' {
                if best[start + 1].as_ref().is_none_or(|b| b.0 < score) {
                    best[start + 1] = Some((score, start, String::new()));
                }
                continue;
            }
            for end in start + 1..=n.min(start + MAX_READING) {
                let part = &typed[start..end];
                if part.ends_with('\'') {
                    break;
                }
                let Some((weight, text)) = self.ranked(part).into_iter().next() else { continue };
                let total = score + weight - WORD_COST - 6_000;
                if best[end].as_ref().is_none_or(|b| b.0 < total) {
                    best[end] = Some((total, start, text));
                }
            }
        }
        let mut words = Vec::new();
        let mut at = n;
        while at > 0 {
            let (_, from, text) = best[at].as_ref()?;
            words.push(text.as_str());
            at = *from;
        }
        words.reverse();
        Some(words.concat())
    }

    fn punctuation(&mut self, c: char) -> &'static str {
        if c == '"' {
            self.quote_open = !self.quote_open;
            return if self.quote_open { "“" } else { "”" };
        }
        MARKS.iter().find(|(ascii, _)| *ascii == c).map_or("", |(_, mark)| mark)
    }
}

const MARKS: [(char, &str); 13] = [
    (',', "，"),
    ('.', "。"),
    ('?', "？"),
    ('!', "！"),
    (';', "；"),
    (':', "："),
    ('\\', "、"),
    ('(', "（"),
    (')', "）"),
    ('<', "《"),
    ('>', "》"),
    ('^', "……"),
    ('_', "——"),
];

fn is_mapped(c: char) -> bool {
    c == '"' || MARKS.iter().any(|(ascii, _)| *ascii == c)
}
