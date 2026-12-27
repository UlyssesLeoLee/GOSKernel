//! gos-edit: buffer, selection, undo, search and highlighting.

use gos_edit::{Buffer, Language, Motion, Pos, Token};

fn typed(text: &str) -> Buffer {
    let mut b = Buffer::new("");
    for c in text.chars() {
        b.type_text(&c.to_string());
    }
    b
}

#[test]
fn text_round_trips_with_its_line_endings() {
    for text in ["", "a", "a\n", "\n\n", "一\r\n二\r\n"] {
        assert_eq!(Buffer::new(text).text(), text, "{text:?}");
    }
}

#[test]
fn positions_count_characters() {
    let mut b = Buffer::new("图论 OS\n短");
    b.move_caret(Motion::LineEnd, false);
    assert_eq!(b.caret(), Pos::new(0, 5));
    b.move_caret(Motion::Down(1), false);
    assert_eq!(b.caret(), Pos::new(1, 1));
    b.move_caret(Motion::Up(1), false);
    assert_eq!(b.caret(), Pos::new(0, 5), "the column is remembered");
    b.move_caret(Motion::WordLeft, false);
    assert_eq!(b.caret(), Pos::new(0, 3));
    b.backspace();
    b.backspace();
    assert_eq!(b.text(), "图OS\n短");
    b.move_caret(Motion::End, false);
    b.move_caret(Motion::Right, false);
    b.delete();
    assert_eq!(b.caret(), Pos::new(1, 1));
    b.place(Pos::new(99, 99), false);
    assert_eq!(b.caret(), Pos::new(1, 1));
}

#[test]
fn typing_undoes_word_by_word() {
    let mut b = typed("let x");
    assert!(b.is_modified());
    b.undo();
    assert_eq!(b.text(), "let");
    b.redo();
    assert_eq!(b.text(), "let x");
    b.undo();
    b.undo();
    assert_eq!(b.text(), "");
    assert!(!b.is_modified() && !b.undo());
}

#[test]
fn saved_state_is_tracked_through_undo() {
    let mut b = typed("a");
    b.mark_saved();
    b.type_text("b");
    assert!(b.is_modified());
    b.undo();
    assert!(!b.is_modified() && b.text() == "a");
    b.undo();
    assert!(b.is_modified());
    b.type_text("z");
    assert!(b.is_modified(), "the saved text can no longer be reached");
}

#[test]
fn selection_is_replaced_and_restored() {
    let mut b = Buffer::new("one\ntwo\nthree");
    b.select(Pos::new(0, 1), Pos::new(2, 2));
    assert_eq!(b.selected_text(), "ne\ntwo\nth");
    b.insert("X\nY");
    assert_eq!(b.text(), "oX\nYree");
    assert_eq!(b.caret(), Pos::new(1, 1));
    b.undo();
    assert_eq!(b.text(), "one\ntwo\nthree");
    b.select_word(Pos::new(2, 2));
    assert_eq!(b.selected_text(), "three");
    b.move_caret(Motion::Left, false);
    assert_eq!(b.caret(), Pos::new(2, 0));
}

#[test]
fn enter_and_tab_follow_the_code() {
    let mut b = typed("fn a() {}");
    b.move_caret(Motion::Left, false);
    b.newline();
    assert_eq!(b.text(), "fn a() {\n    \n}");
    assert_eq!(b.caret(), Pos::new(1, 4));
    b.type_text("x");
    b.newline();
    assert_eq!(b.caret(), Pos::new(2, 4));
    b.backspace();
    assert_eq!(b.caret(), Pos::new(2, 0));
    let mut b = Buffer::new("a\n\nb");
    b.select_all();
    b.indent();
    assert_eq!(b.text(), "    a\n\n    b");
    b.outdent();
    b.outdent();
    assert_eq!(b.text(), "a\n\nb");
    b.toggle_comment("//");
    assert_eq!(b.text(), "// a\n\n// b");
    b.toggle_comment("//");
    assert_eq!(b.text(), "a\n\nb");
}

#[test]
fn search_wraps_and_replace_is_one_step() {
    let mut b = Buffer::new("Foo 图foo\nfoo");
    assert!(b.find("foo", false) && b.caret() == Pos::new(0, 3));
    assert!(b.find("foo", false) && b.caret() == Pos::new(0, 8));
    assert!(b.find("foo", false) && b.find("foo", false));
    assert_eq!(b.caret(), Pos::new(0, 3));
    assert!(b.find("foo", true) && b.caret() == Pos::new(1, 3));
    assert_eq!(b.matches("Foo").len(), 1);
    assert!(!b.find("bar", false) && b.matches("").is_empty());
    assert_eq!(b.replace_all("foo", "图"), 3);
    assert_eq!(b.text(), "图 图图\n图");
    b.undo();
    assert_eq!(b.text(), "Foo 图foo\nfoo");
}

#[test]
fn templates_keep_the_indentation() {
    let mut b = typed("    fnm");
    assert_eq!(b.typed_prefix(), "fnm");
    b.insert_template(3, "fn main() {\\n    $0\\n}");
    assert_eq!(b.text(), "    fn main() {\n        \n    }");
    assert_eq!(b.caret(), Pos::new(1, 8));
}

#[test]
fn highlighting() {
    use Token::*;
    let rust = Language::of("RS").unwrap();
    let mut open = false;
    let kinds = |line: &str, open: &mut bool| rust.highlight(line, open);
    assert_eq!(kinds("fn x", &mut open), [Keyword, Keyword, Plain, Plain]);
    assert_eq!(kinds("\"\\\"\"1", &mut open), [Text, Text, Text, Text, Number]);
    assert_eq!(kinds("\"图", &mut open), [Text, Text]);
    assert_eq!(kinds("a/*", &mut open), [Plain, Comment, Comment]);
    assert!(open);
    assert_eq!(kinds("*/b", &mut open), [Comment, Comment, Plain]);
    assert!(!open);
    assert_eq!(kinds("//", &mut open), [Comment, Comment]);
    assert!(Language::of("bin").is_none());
}

/// Random edits, then undo everything and redo everything.
#[test]
fn undo_and_redo_are_exact() {
    let mut seed = 1u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        ((seed >> 16) % n) as usize
    };
    let start = "fn 主() {\n    x\n}\n";
    let mut b = Buffer::new(start);
    for _ in 0..450 {
        let pos = Pos::new(next(8), next(12));
        b.place(pos, next(3) == 0);
        match next(9) {
            0 => b.backspace(),
            1 => b.delete(),
            2 => b.newline(),
            3 => b.indent(),
            4 => b.outdent(),
            5 => b.insert("多\n行"),
            6 => b.toggle_comment("//"),
            7 => drop(b.replace_all("x", "yx")),
            _ => b.type_text("x"),
        }
        assert!(!b.lines().is_empty() && b.lines().iter().all(|l| !l.contains('\n')));
    }
    let end = b.text();
    while b.undo() {}
    assert_eq!(b.text(), start);
    while b.redo() {}
    assert_eq!(b.text(), end);
}
