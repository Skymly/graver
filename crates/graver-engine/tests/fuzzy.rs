use graver_engine::{Engine, Frequencies, FuzzyPairs, Input, KeyEvent, KeyKind, Modifiers, Update};
use std::sync::Arc;

fn press(engine: &mut Engine, kind: KeyKind) -> Update {
    engine.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Modifiers::default(),
    }))
}

fn type_code(engine: &mut Engine, code: &str) -> Update {
    let mut chars = code.chars();
    let first = press(engine, KeyKind::Char(chars.next().unwrap()));
    chars.fold(first, |_, ch| press(engine, KeyKind::Char(ch)))
}

#[test]
fn legacy_retroflex_and_correction_remain_independent_of_new_pairs() {
    let mut e = Engine::pinyin();
    e.configure_pinyin(9, false, false);
    let exact = type_code(&mut e, "shi").candidates;
    e.handle(Input::Reset);
    e.configure_pinyin(9, true, true);
    assert_eq!(type_code(&mut e, "shi").candidates, exact);
    assert_eq!(
        press(&mut e, KeyKind::Digit(2)).commit.as_deref(),
        Some("时")
    );
    for (code, text, present) in [
        ("gognping", "公平", true),
        ("zongguo", "中国", true),
        ("cenggong", "成功", true),
        ("surufa", "输入法", true),
        ("niangge", "两个", false),
        ("penyou", "朋友", false),
    ] {
        let page = type_code(&mut e, code);
        assert_eq!(
            page.candidates.iter().any(|c| c.text == text),
            present,
            "{code}"
        );
        e.handle(Input::Reset);
    }
    e.set_fuzzy_pairs(FuzzyPairs {
        en_eng: true,
        ..FuzzyPairs::default()
    });
    assert!(
        !type_code(&mut e, "zongguo")
            .candidates
            .iter()
            .any(|c| c.text == "中国")
    );
    e.handle(Input::Reset);
    assert!(
        type_code(&mut e, "penyou")
            .candidates
            .iter()
            .any(|c| c.text == "朋友")
    );
}

#[test]
fn frequency_cannot_promote_or_learn_a_fuzzy_selection_on_later_pages() {
    let mut e = Engine::pinyin();
    e.configure_pinyin(3, false, false);
    e.set_fuzzy_pairs(FuzzyPairs {
        an_ang: true,
        ..FuzzyPairs::default()
    });
    let counts = Arc::new(Frequencies::from([("方法".into(), u32::MAX)]));
    for (code, learn) in [("fanfa", false), ("fangfa", true)] {
        e.set_learning(Some(Arc::clone(&counts)), false);
        let mut page = type_code(&mut e, code);
        if !learn {
            assert_eq!(page.candidates[0].text, "犯法");
            page = press(&mut e, KeyKind::PageDown);
            assert_eq!(page.page, 1);
        }
        assert_eq!(page.candidates[0].text, "方法");
        assert_eq!(
            press(&mut e, KeyKind::Digit(1)).commit.as_deref(),
            Some("方法")
        );
        assert_eq!(e.take_selected_word().as_deref(), learn.then_some("方法"));
    }
}
