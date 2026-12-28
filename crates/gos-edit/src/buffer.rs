use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A caret position: line, and characters before it on that line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Pos { line, col }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up(usize),
    Down(usize),
    LineStart,
    LineEnd,
    Start,
    End,
}

/// `removed` at `at` became `inserted`.
#[derive(Clone, Debug)]
struct Edit {
    at: Pos,
    removed: String,
    inserted: String,
    caret_before: Pos,
    /// Typing continues this step instead of starting another.
    open: bool,
}

const MAX_UNDO: usize = 500;
const TAB: &str = "    ";

#[derive(Clone, Debug)]
pub struct Buffer {
    /// Never empty; no line contains a line break.
    lines: Vec<String>,
    crlf: bool,
    caret: Pos,
    /// The other end of the selection.
    anchor: Pos,
    /// Column that vertical motion tries to keep.
    goal: usize,
    undo: Vec<Edit>,
    /// Undo steps currently applied; those after it can be redone.
    applied: usize,
    /// `applied` when last saved; `None` once that state is unreachable.
    saved: Option<usize>,
    revision: u64,
}

fn byte_at(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
}

fn len(line: &str) -> usize {
    line.chars().count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Buffer {
            lines: text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).into()).collect(),
            crlf: text.contains("\r\n"),
            caret: Pos::default(),
            anchor: Pos::default(),
            goal: 0,
            undo: Vec::new(),
            applied: 0,
            saved: Some(0),
            revision: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn caret(&self) -> Pos {
        self.caret
    }

    /// Changes with every edit.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Start and end of the selection, equal when there is none.
    pub fn selection(&self) -> (Pos, Pos) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.applied)
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.applied);
        self.close_step();
    }

    fn clamp(&self, pos: Pos) -> Pos {
        let line = pos.line.min(self.lines.len() - 1);
        Pos { line, col: pos.col.min(len(&self.lines[line])) }
    }

    fn end(&self) -> Pos {
        self.clamp(Pos::new(usize::MAX, usize::MAX))
    }

    /// Put the caret at `pos`; `select` keeps the other end of the selection.
    pub fn place(&mut self, pos: Pos, select: bool) {
        self.caret = self.clamp(pos);
        self.goal = self.caret.col;
        if !select {
            self.anchor = self.caret;
        }
        self.close_step();
    }

    pub fn select(&mut self, from: Pos, to: Pos) {
        self.place(from, false);
        self.place(to, true);
    }

    pub fn select_all(&mut self) {
        self.select(Pos::default(), self.end());
    }

    pub fn select_word(&mut self, pos: Pos) {
        let pos = self.clamp(pos);
        let line = &self.lines[pos.line];
        let before = line.chars().take(pos.col).collect::<Vec<_>>();
        let start = pos.col - before.iter().rev().take_while(|&&c| is_word(c)).count();
        let end = pos.col + line.chars().skip(pos.col).take_while(|&c| is_word(c)).count();
        self.select(Pos::new(pos.line, start), Pos::new(pos.line, end));
    }

    pub fn move_caret(&mut self, motion: Motion, select: bool) {
        // Without shift, left and right first collapse a selection.
        if !select && self.has_selection() {
            let (start, end) = self.selection();
            match motion {
                Motion::Left => return self.place(start, false),
                Motion::Right => return self.place(end, false),
                _ => {}
            }
        }
        let Pos { line, col } = self.caret;
        let vertical = |to: usize| (Pos::new(to, self.goal), Some(self.goal));
        let (to, goal) = match motion {
            Motion::Left => (self.step_left(self.caret), None),
            Motion::Right => (self.step_right(self.caret), None),
            Motion::WordLeft => (self.word_left(), None),
            Motion::WordRight => (self.word_right(), None),
            Motion::Up(n) if line == 0 && n > 0 => (Pos::default(), None),
            Motion::Up(n) => vertical(line.saturating_sub(n)),
            Motion::Down(_) if line + 1 == self.lines.len() => (self.end(), None),
            Motion::Down(n) => vertical(line + n),
            Motion::LineStart => {
                // First the indentation, then column zero.
                let indent = self.indent_of(line);
                (Pos::new(line, if col == indent { 0 } else { indent }), None)
            }
            Motion::LineEnd => (Pos::new(line, usize::MAX), None),
            Motion::Start => (Pos::default(), None),
            Motion::End => (self.end(), None),
        };
        self.place(to, select);
        if let Some(goal) = goal {
            self.goal = goal;
        }
    }

    fn step_left(&self, p: Pos) -> Pos {
        match p {
            Pos { line: 0, col: 0 } => p,
            Pos { line, col: 0 } => Pos::new(line - 1, len(&self.lines[line - 1])),
            Pos { line, col } => Pos::new(line, col - 1),
        }
    }

    fn step_right(&self, p: Pos) -> Pos {
        if p.col < len(&self.lines[p.line]) {
            Pos::new(p.line, p.col + 1)
        } else if p.line + 1 < self.lines.len() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    fn word_left(&self) -> Pos {
        let Pos { line, col } = self.caret;
        if col == 0 {
            return self.step_left(self.caret);
        }
        let mut before = self.lines[line].chars().take(col).collect::<Vec<_>>();
        while before.last().is_some_and(|&c| !is_word(c)) {
            before.pop();
        }
        while before.last().is_some_and(|&c| is_word(c)) {
            before.pop();
        }
        Pos::new(line, before.len())
    }

    fn word_right(&self) -> Pos {
        let Pos { line, col } = self.caret;
        let mut rest = self.lines[line].chars().skip(col).peekable();
        if rest.peek().is_none() {
            return self.step_right(self.caret);
        }
        let mut to = col;
        while rest.next_if(|&c| is_word(c)).is_some() {
            to += 1;
        }
        while rest.next_if(|&c| !is_word(c)).is_some() {
            to += 1;
        }
        Pos::new(line, to)
    }

    fn indent_of(&self, line: usize) -> usize {
        self.lines[line].chars().take_while(|c| c.is_whitespace()).count()
    }

    pub fn slice(&self, from: Pos, to: Pos) -> String {
        if from.line == to.line {
            let line = &self.lines[from.line];
            return line[byte_at(line, from.col)..byte_at(line, to.col)].into();
        }
        let first = &self.lines[from.line];
        let last = &self.lines[to.line];
        let mut out = String::from(&first[byte_at(first, from.col)..]);
        for line in &self.lines[from.line + 1..to.line] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&last[..byte_at(last, to.col)]);
        out
    }

    pub fn selected_text(&self) -> String {
        let (from, to) = self.selection();
        self.slice(from, to)
    }

    /// Where `text` ends when it starts at `at`.
    fn end_of(at: Pos, text: &str) -> Pos {
        match text.rfind('\n') {
            None => Pos::new(at.line, at.col + len(text)),
            Some(i) => Pos::new(at.line + text.matches('\n').count(), len(&text[i + 1..])),
        }
    }

    /// The only place that changes `lines`.
    fn splice(&mut self, from: Pos, to: Pos, text: &str) {
        let head = &self.lines[from.line][..byte_at(&self.lines[from.line], from.col)];
        let tail = &self.lines[to.line][byte_at(&self.lines[to.line], to.col)..];
        let joined = alloc::format!("{head}{text}{tail}");
        self.lines.splice(from.line..=to.line, joined.split('\n').map(String::from));
        self.revision += 1;
    }

    fn close_step(&mut self) {
        if let Some(edit) = self.undo[..self.applied].last_mut() {
            edit.open = false;
        }
    }

    fn replace(&mut self, from: Pos, to: Pos, text: &str, typing: bool) {
        let removed = self.slice(from, to);
        if removed.is_empty() && text.is_empty() {
            return;
        }
        let caret_before = self.caret;
        self.splice(from, to, text);
        self.caret = Self::end_of(from, text);
        self.anchor = self.caret;
        self.goal = self.caret.col;

        self.undo.truncate(self.applied);
        if self.saved.is_some_and(|s| s > self.applied) {
            self.saved = None;
        }
        if let Some(last) = self.undo.last_mut().filter(|e| e.open && typing && removed.is_empty()) {
            if Self::end_of(last.at, &last.inserted) == from {
                last.inserted.push_str(text);
                return;
            }
        }
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
            self.saved = self.saved.and_then(|s| s.checked_sub(1));
        }
        self.undo.push(Edit { at: from, removed, inserted: text.into(), caret_before, open: typing });
        self.applied = self.undo.len();
    }

    /// Replace the selection with `text`, as one undo step.
    pub fn insert(&mut self, text: &str) {
        let (from, to) = self.selection();
        let text = text.replace('\r', "").replace('\t', TAB);
        self.replace(from, to, &text, false);
    }

    /// Like [`Buffer::insert`] for typed text: consecutive words undo together.
    pub fn type_text(&mut self, text: &str) {
        let (from, to) = self.selection();
        if text.starts_with(' ') {
            self.close_step();
        }
        self.replace(from, to, text, true);
    }

    /// Line break that keeps the indentation, one deeper after an opening bracket.
    pub fn newline(&mut self) {
        let (from, to) = self.selection();
        let line = &self.lines[from.line];
        let before = &line[..byte_at(line, from.col)];
        let indent: String = before.chars().take_while(|c| c.is_whitespace()).collect();
        let opens = before.trim_end().ends_with(['{', '(', '[', ':']);
        let closes = self.lines[to.line].chars().nth(to.col).is_some_and(|c| matches!(c, '}' | ')' | ']'));
        let mut text = alloc::format!("\n{indent}");
        if opens {
            text.push_str(TAB);
        }
        if opens && closes {
            text.push('\n');
            text.push_str(&indent);
        }
        self.replace(from, to, &text, false);
        if opens && closes {
            self.place(Pos::new(from.line + 1, len(&indent) + TAB.len()), false);
        }
    }

    pub fn backspace(&mut self) {
        let (from, to) = self.selection();
        if from != to {
            return self.replace(from, to, "", false);
        }
        // Inside indentation, one press removes one level.
        let line = &self.lines[to.line];
        let in_indent = to.col > 0 && line.chars().take(to.col).all(|c| c == ' ');
        let from = if in_indent {
            Pos::new(to.line, (to.col - 1) / TAB.len() * TAB.len())
        } else {
            self.step_left(to)
        };
        self.replace(from, to, "", false);
    }

    pub fn delete(&mut self) {
        let (from, to) = self.selection();
        let to = if from == to { self.step_right(to) } else { to };
        self.replace(from, to, "", false);
    }

    /// Tab: indent the selected lines, or insert spaces up to the next stop.
    pub fn indent(&mut self) {
        let (from, to) = self.selection();
        if from.line == to.line {
            let pad = TAB.len() - from.col % TAB.len();
            return self.replace(from, to, &TAB[..pad], false);
        }
        self.each_selected_line(|line| {
            if line.is_empty() { String::new() } else { alloc::format!("{TAB}{line}") }
        });
    }

    pub fn outdent(&mut self) {
        self.each_selected_line(|line| {
            let spaces = line.chars().take(TAB.len()).take_while(|&c| c == ' ').count();
            line[spaces..].into()
        });
    }

    /// Comment the selected lines out, or back in when all of them are.
    pub fn toggle_comment(&mut self, mark: &str) {
        let (from, to) = self.selection();
        let commented = self.lines[from.line..=to.line]
            .iter()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with(mark));
        self.each_selected_line(|line| {
            let (indent, body) = line.split_at(line.len() - line.trim_start().len());
            if body.is_empty() {
                line.into()
            } else if commented {
                let body = &body[mark.len()..];
                alloc::format!("{indent}{}", body.strip_prefix(' ').unwrap_or(body))
            } else {
                alloc::format!("{indent}{mark} {body}")
            }
        });
    }

    fn each_selected_line(&mut self, change: impl Fn(&str) -> String) {
        let (from, to) = self.selection();
        let single = !self.has_selection();
        let end = Pos::new(to.line, len(&self.lines[to.line]));
        let changed: Vec<String> = self.lines[from.line..=to.line].iter().map(|l| change(l)).collect();
        if changed[..] == self.lines[from.line..=to.line] {
            return;
        }
        let shift = len(&changed[changed.len() - 1]) as isize - end.col as isize;
        self.replace(Pos::new(from.line, 0), end, &changed.join("\n"), false);
        if single {
            self.place(Pos::new(to.line, to.col.saturating_add_signed(shift)), false);
        } else {
            self.select(Pos::new(from.line, 0), Pos::new(to.line, usize::MAX));
        }
    }

    /// Insert a template: `\n` in `text` is a line break, `$0` the caret.
    /// `typed` characters before the caret are replaced.
    pub fn insert_template(&mut self, typed: usize, text: &str) {
        let to = self.selection().1;
        let from = Pos::new(to.line, to.col.saturating_sub(typed));
        let line = &self.lines[to.line];
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let text = text.replace("\\n", &alloc::format!("\n{indent}"));
        let caret = text.find("$0").map(|i| Self::end_of(from, &text[..i]));
        self.replace(from, to, &text.replacen("$0", "", 1), false);
        if let Some(caret) = caret {
            self.place(caret, false);
        }
    }

    /// Letters of the identifier right before the caret.
    pub fn typed_prefix(&self) -> &str {
        let line = &self.lines[self.caret.line];
        let before = &line[..byte_at(line, self.caret.col)];
        let start = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_').len();
        &before[start..]
    }

    pub fn undo(&mut self) -> bool {
        if self.applied == 0 {
            return false;
        }
        self.applied -= 1;
        let edit = self.undo[self.applied].clone();
        self.splice(edit.at, Self::end_of(edit.at, &edit.inserted), &edit.removed);
        self.place(edit.caret_before, false);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.undo.get(self.applied).cloned() else { return false };
        self.applied += 1;
        self.splice(edit.at, Self::end_of(edit.at, &edit.removed), &edit.inserted);
        self.place(Self::end_of(edit.at, &edit.inserted), false);
        true
    }

    /// Select the next match after the caret, wrapping around.  ASCII case is
    /// ignored unless the query contains a capital.
    pub fn find(&mut self, query: &str, backwards: bool) -> bool {
        let hits = self.matches(query);
        let (start, end) = self.selection();
        let next = if backwards {
            hits.iter().rev().find(|h| **h < start).or(hits.last())
        } else {
            hits.iter().find(|h| **h >= end).or(hits.first())
        };
        let Some(&at) = next else { return false };
        self.select(at, Self::end_of(at, query));
        true
    }

    pub fn matches(&self, query: &str) -> Vec<Pos> {
        let mut out = Vec::new();
        if query.is_empty() || query.contains('\n') {
            return out;
        }
        let exact = query.bytes().any(|b| b.is_ascii_uppercase());
        for (line, text) in self.lines.iter().enumerate() {
            let mut at = 0;
            while let Some(found) = text.as_bytes()[at..].windows(query.len()).position(|w| {
                if exact { w == query.as_bytes() } else { w.eq_ignore_ascii_case(query.as_bytes()) }
            }) {
                at += found;
                out.push(Pos::new(line, len(&text[..at])));
                at += query.len();
            }
        }
        out
    }

    /// Replace every match as one undo step; returns how many there were.
    pub fn replace_all(&mut self, query: &str, with: &str) -> usize {
        let hits = self.matches(query);
        let caret = self.caret;
        let mut lines = vec![];
        for (i, line) in self.lines.iter().enumerate() {
            let mut out = String::new();
            let mut done = 0;
            for hit in hits.iter().filter(|h| h.line == i) {
                let at = byte_at(line, hit.col);
                out.push_str(&line[done..at]);
                out.push_str(with);
                done = at + query.len();
            }
            out.push_str(&line[done..]);
            lines.push(out);
        }
        if !hits.is_empty() {
            self.replace(Pos::default(), self.end(), &lines.join("\n"), false);
            self.place(caret, false);
        }
        hits.len()
    }
}
