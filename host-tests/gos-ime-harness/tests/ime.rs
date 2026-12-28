//! gos-ime: dictionary graph, state machine, templates and glyphs.

use gos_ime::{glyph, templates, Dictionary, Engine, Key};

fn chinese() -> Engine {
    let mut e = Engine::default();
    e.set_chinese(true);
    e
}

fn type_in(e: &mut Engine, text: &str) -> String {
    text.chars()
        .map(|c| {
            let out = e.key(Key::Char(c));
            if out.consumed { out.commit } else { c.to_string() }
        })
        .collect()
}

#[test]
fn dictionary_is_sorted_and_every_word_has_glyphs() {
    let d = Dictionary::get();
    let mut last = "";
    for i in 0..d.reading_count() {
        assert!(last < d.reading(i));
        last = d.reading(i);
        assert_eq!(d.find(last), Some(i));
        let words: Vec<_> = d.words(i).collect();
        assert!(!words.is_empty() && words.windows(2).all(|w| w[0].weight >= w[1].weight));
        for w in words {
            assert!(d.text(w).chars().all(|c| glyph(c).is_some()));
        }
    }
    assert_eq!(d.find("notpinyin"), None);
    assert_eq!(d.find("zzzz"), None);
}

#[test]
fn common_text_comes_out_first() {
    for (typed, expect) in [
        ("nihao", "你好"),
        ("zhongguo", "中国"),
        ("xitong", "系统"),
        ("wenjian", "文件"),
        ("women", "我们"),
        ("wo", "我"),
        ("womenshizhongguoren", "我们是中国人"),
        ("zhegexitongkeyiyong", "这个系统可以用"),
    ] {
        assert_eq!(type_in(&mut chinese(), &format!("{typed} ")), expect, "{typed}");
    }
}

#[test]
fn direct_mode_passes_everything_through() {
    let mut e = Engine::default();
    assert_eq!(type_in(&mut e, "nihao, 1\"x\""), "nihao, 1\"x\"");
    let mut e = chinese();
    for key in [Key::Enter, Key::Escape, Key::Backspace, Key::Up, Key::PageDown] {
        assert!(!e.key(key).consumed, "{key:?} belongs to the application");
    }
    assert_eq!(type_in(&mut e, "3 A"), "3 A");
}

#[test]
fn composition_keys() {
    let mut e = chinese();
    type_in(&mut e, "nih");
    e.key(Key::Backspace);
    assert_eq!(e.preedit(), ("", "ni"));
    assert_eq!(e.key(Key::Enter).commit, "ni", "enter commits the letters");
    type_in(&mut e, "ni");
    assert_eq!(e.key(Key::Escape).commit, "");
    assert!(!e.is_composing());
    type_in(&mut e, "shi");
    let first = e.page().to_vec();
    e.key(Key::PageDown);
    assert_eq!(e.pages().0, 1);
    assert!(!first.contains(&e.page()[0]));
    e.key(Key::Char('-'));
    assert_eq!(e.page(), first);
    e.key(Key::PageUp);
    assert_eq!(e.pages().0, 0, "stays on the first page");
    e.key(Key::Down);
    let second = first[1].text.clone();
    assert_eq!(e.key(Key::Char(' ')).commit, second);
}

#[test]
fn punctuation_is_chinese_and_ends_a_composition() {
    let mut e = chinese();
    assert_eq!(type_in(&mut e, "nihao,\"wo\"."), "你好，“我”。");
    assert_eq!(type_in(&mut e, "wo@"), "我@");
}

#[test]
fn long_input_can_be_chosen_piece_by_piece() {
    let mut e = chinese();
    type_in(&mut e, "nihaoma");
    let pick = e.page().iter().position(|c| c.text == "你好" && c.letters == 5);
    let index = pick.expect("a word for the first part is offered");
    let out = e.key(Key::Char(char::from(b'1' + index as u8)));
    assert_eq!(out.commit, "", "nothing is written before the end");
    assert_eq!(e.preedit(), ("你好", "ma"));
    e.key(Key::Backspace);
    e.key(Key::Backspace);
    assert_eq!(e.preedit(), ("", "nihao"), "the chosen part opens again");
    assert_eq!(e.key(Key::Char(' ')).commit, "你好");
}

#[test]
fn separators_force_syllables() {
    let mut e = chinese();
    type_in(&mut e, "xi'an");
    assert_eq!(e.page()[0].text, "西安");
    assert!(e.page().iter().all(|c| c.letters < 5 || c.text.chars().count() > 1));
    e.key(Key::Escape);
    type_in(&mut e, "ni'");
    assert_eq!(e.key(Key::Char(' ')).commit, "你");
}

#[test]
fn choices_strengthen_edges() {
    let mut e = chinese();
    type_in(&mut e, "shi");
    let third = e.page()[2].text.clone();
    for _ in 0..3 {
        if !e.is_composing() {
            type_in(&mut e, "shi");
        }
        let at = e.page().iter().position(|c| c.text == third).unwrap();
        let out = e.key(Key::Char(char::from(b'1' + at as u8)));
        assert_eq!(out.learned, Some(("shi".into(), third.clone())));
    }
    type_in(&mut e, "shi");
    assert_eq!(e.page()[0].text, third);

    let mut fresh = chinese();
    fresh.teach("gousi", "狗思", 2);
    type_in(&mut fresh, "gousi");
    assert!(fresh.page().iter().any(|c| c.text == "狗思"), "new words come back from the store");
}

#[test]
fn any_key_sequence_is_safe() {
    let mut seed = 7u32;
    let mut e = chinese();
    for _ in 0..6_000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let r = (seed >> 16) as usize;
        let key = match r % 40 {
            0 => Key::Backspace,
            1 => Key::Enter,
            2 => Key::Up,
            3 => Key::Down,
            4 => Key::PageUp,
            5 => Key::PageDown,
            6 => Key::Escape,
            7 => Key::Char('\''),
            8 => Key::Char('9'),
            9 => Key::Char(','),
            _ => Key::Char(char::from(b'a' + (r / 40 % 26) as u8)),
        };
        let wanted = e.wants(key);
        assert_eq!(e.key(key).consumed, wanted);
        assert!(e.highlighted() < e.page().len().max(1));
    }
}

#[test]
fn templates_follow_the_language() {
    let rust = templates("rs", "fn");
    assert_eq!(rust[0].trigger, "fn");
    assert!(rust.iter().any(|t| t.trigger == "fnm" && t.text.contains("$0")));
    assert!(templates("py", "def").iter().all(|t| t.text.starts_with("def")));
    assert!(templates("txt", "fn").is_empty());
    assert!(templates("rs", "").is_empty());
}
