use KeyKind::*;
use graver_engine::{Engine, Input, KeyEvent, KeyKind, Modifiers, Update};
use std::sync::Arc;

fn press(e: &mut Engine, kind: KeyKind) -> Update {
    let update = e.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Modifiers {
            shift: matches!(kind, Char('A'..='Z' | '@' | '?' | ':' | '&')),
            ..Default::default()
        },
    }));
    assert!(update.consumed, "{kind:?}: {update:?}");
    assert!(update.preedit.encode_utf16().count() <= 512);
    update
}

fn type_text(e: &mut Engine, code: &str) -> Update {
    let mut last = None;
    for c in code.chars() {
        let key = c.to_digit(10).map_or(Char(c), |n| Digit(n as u8));
        let update = press(e, key);
        assert_eq!(update.commit, None, "premature commit on {c} in {code}");
        last = Some(update);
    }
    last.unwrap()
}

#[test]
fn addresses_do_not_convert_or_learn_even_when_digits_and_page_keys_are_typed() {
    let mut e = Engine::pinyin();
    for code in [
        "https://example.org/a?b=1",
        "http://a/B-1_~%20#foo+bar&x=42",
        "ftp://x",
        "a@b.cn",
        "www.example.com",
        "mail.foo",
        "news.foo",
        "bbs.foo",
        "blog.foo",
        "aB@Example.cn",
    ] {
        for finish in [Space, Enter] {
            e.set_learning(Some(Arc::default()), false);
            let update = type_text(&mut e, code);
            assert_eq!(update.preedit, code);
            assert!(update.candidates.is_empty());
            assert_eq!(press(&mut e, finish).commit.as_deref(), Some(code));
            assert!(e.take_selected_word().is_none());
        }
    }
}

#[test]
fn editing_an_address_recomputes_the_mode() {
    let mut e = Engine::pinyin();
    for trigger in ["www.", "ni@", "https:"] {
        type_text(&mut e, trigger);
        let update = press(&mut e, Backspace);
        let mut baseline = Engine::pinyin();
        assert_eq!(
            update,
            type_text(&mut baseline, &trigger[..trigger.len() - 1])
        );
        assert!(press(&mut e, Escape).preedit.is_empty());
    }
    type_text(&mut e, "a@b.cn");
    press(&mut e, Left);
    assert_eq!(press(&mut e, Char('o')).preedit, "a@b.con");
    assert_eq!(press(&mut e, Delete).preedit, "a@b.co");
    assert!(press(&mut e, Escape).commit.is_none());
    assert_eq!(type_text(&mut e, "nihao").candidates[0].text, "你好");
}

#[test]
fn mixed_case_preserves_the_literal_tail_and_offers_the_original() {
    let mut e = Engine::pinyin();
    for (code, expected) in [
        ("xiaoCase", "小Case"),
        ("iPhone", "iPhone"),
        ("nihaoRustAPI", "你好RustAPI"),
    ] {
        e.set_learning(Some(Arc::default()), false);
        let page = type_text(&mut e, code);
        assert_eq!(page.preedit, code);
        assert_eq!(page.candidates[0].text, expected);
        assert!(page.candidates.iter().any(|item| item.text == code));
        assert_eq!(press(&mut e, Space).commit.as_deref(), Some(expected));
        assert!(e.take_selected_word().is_none());
        type_text(&mut e, code);
        assert_eq!(press(&mut e, Enter).commit.as_deref(), Some(code));
    }
    type_text(&mut e, "ni'hao");
    press(&mut e, Digit(0));
    assert_eq!(press(&mut e, Digit(1)).preedit, "你hao");
    assert_eq!(type_text(&mut e, "API").preedit, "你haoAPI");
    assert_eq!(
        press(&mut e, Char('!')).commit.as_deref(),
        Some("你好API！")
    );
    type_text(&mut e, "xiaoC");
    let after = press(&mut e, Backspace);
    assert_eq!(after.preedit, "xiao");
    assert_eq!(after.candidates[0].text, "小");
}

#[test]
fn middle_edits_and_segment_undo_preserve_a_hundred_and_twenty_keys() {
    let mut e = Engine::pinyin();
    let code = "nihao".repeat(24);
    let page = type_text(&mut e, &code);
    assert_eq!(page.preedit, code);
    let target = "你好".repeat(24);
    assert_eq!(page.candidates[0].text, target);
    for _ in 0..60 {
        press(&mut e, Left);
    }
    let mut edited = code.clone();
    edited.insert(60, 'x');
    assert_eq!(press(&mut e, Char('x')).preedit, edited);
    press(&mut e, Left);
    assert_eq!(press(&mut e, Delete).preedit, code);
    let mut history = vec![code.clone()];
    for _ in 0..4 {
        press(&mut e, Digit(0));
        history.push(press(&mut e, Digit(1)).preedit);
    }
    assert_eq!(history[4], format!("你好你好{}", &code[10..]));
    for expected in history[..4].iter().rev() {
        assert_eq!(press(&mut e, Backspace).preedit, *expected);
    }
    assert_eq!(
        press(&mut e, Space).commit.as_deref(),
        Some(target.as_str())
    );
}

#[test]
fn uncapped_past_128_keys_but_bounded_even_with_a_paired_suffix() {
    let mut e = Engine::pinyin();
    e.set_punctuation(graver_engine::Punctuation {
        auto_pair_punctuation: true,
        ..Default::default()
    });
    let code = format!("https://{}", "a".repeat(600));
    let page = type_text(&mut e, &code);
    assert_eq!(page.preedit, &code[..510]);
    assert_eq!(page.cursor, 510);
    let commit = press(&mut e, Char('"'));
    assert_eq!(commit.commit.unwrap(), format!("{}“”", &code[..510]));
    assert_eq!(commit.commit_cursor_back, 1);
}

#[test]
fn editing_at_capacity_reserves_the_original_segment_for_undo() {
    let mut engine = Engine::pinyin();
    let original = "nihao".repeat(30);
    let first = type_text(&mut engine, &original);
    assert_eq!(first.candidates[0].text, "你好".repeat(30));
    press(&mut engine, Digit(0));
    press(&mut engine, Digit(1));
    let update = type_text(&mut engine, &format!("@{}", "z".repeat(400)));
    assert_eq!(update.cursor, 509);
    for _ in 0..508 {
        press(&mut engine, Left);
    }
    let undone = press(&mut engine, Backspace);
    assert_eq!(undone.preedit, format!("{original}@{}", "z".repeat(359)));
    assert_eq!(undone.cursor, 2);
    assert_eq!(press(&mut engine, Enter).commit, Some(undone.preedit));
}
