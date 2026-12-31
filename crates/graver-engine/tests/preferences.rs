use KeyKind::*;
use graver_engine::{Engine, Input, KeyEvent, KeyKind, PhraseBook, PinnedWords, Update};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn press(engine: &mut Engine, kind: KeyKind) -> Update {
    let result = engine.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Default::default(),
    }));
    assert!(result.consumed);
    result
}

fn spell(engine: &mut Engine, code: &str) -> Vec<String> {
    let mut last = None;
    for ch in code.chars() {
        last = Some(press(engine, Char(ch)));
    }
    let update = last.unwrap();
    assert_eq!(update.preedit, code);
    update
        .candidates
        .into_iter()
        .map(|candidate| candidate.text)
        .collect()
}

#[test]
fn output_conversion_preserves_simple_learning_keys_and_disambiguates_the_whole_word() {
    let mut engine = Engine::pinyin();
    for (code, word, rendered) in [
        ("toufa", "头发", "頭髮"),
        ("faxian", "发现", "發現"),
        ("ganzao", "干燥", "乾燥"),
        ("ganhuo", "干活", "幹活"),
        ("huanghou", "皇后", "皇后"),
        ("houmian", "后面", "後面"),
        ("miantiao", "面条", "麵條"),
        ("ruanjian", "软件", "軟件"),
    ] {
        engine.set_learning(Some(Arc::default()), false);
        engine.set_traditional(true);
        assert_eq!(spell(&mut engine, code)[0], rendered);
        engine.set_traditional(false);
        assert_eq!(press(&mut engine, Space).commit.as_deref(), Some(rendered));
        assert_eq!(engine.take_selected_word().as_deref(), Some(word));
        engine.set_traditional(false);
        assert_eq!(spell(&mut engine, code)[0], word);
        assert_eq!(press(&mut engine, Space).commit.as_deref(), Some(word));
    }
    engine.set_traditional(true);
    spell(&mut engine, "toufa");
    assert_eq!(press(&mut engine, Char(']')).commit.as_deref(), Some("髮"));
    spell(&mut engine, "toufa");
    assert_eq!(
        press(&mut engine, Char('.')).commit.as_deref(),
        Some("頭髮。")
    );
    spell(&mut engine, "https://example.org");
    assert_eq!(
        press(&mut engine, Space).commit.as_deref(),
        Some("https://example.org")
    );
}

fn pinned(code: &str, words: &[&str]) -> Arc<PinnedWords> {
    Arc::new(
        [(
            code.to_owned(),
            words.iter().map(|s| s.to_string()).collect(),
        )]
        .into(),
    )
}

#[test]
fn explicit_phrase_positions_win_over_pins_fixed_first_and_counts() {
    let mut engine = Engine::pinyin();
    engine.configure_pinyin(9, false, false);
    engine.set_phrases(Arc::new(PhraseBook::parse("shi=2,短语").unwrap()));
    engine.set_pinned(pinned("shi", &["市", "事", "不存在"]));
    engine.set_learning(
        Some(Arc::new([("使".into(), 42), ("事".into(), 99)].into())),
        true,
    );
    let first = spell(&mut engine, "shi");
    assert_eq!(&first[..6], &["市", "短语", "事", "是", "使", "时"]);
    assert!(!first.iter().any(|text| text == "不存在"));
    engine.set_pinned(pinned("shi", &["事", "市"]));
    assert_eq!(press(&mut engine, Space).commit.as_deref(), Some("市"));
    assert_eq!(engine.take_selected_word().as_deref(), Some("市"));
    engine.set_pinned(pinned("shi", &["事", "市"]));
    assert_eq!(&spell(&mut engine, "shi")[..4], &["事", "短语", "市", "是"]);
    press(&mut engine, Escape);
    engine.set_pinned(Arc::default());
    assert_eq!(&spell(&mut engine, "shi")[..4], &["是", "短语", "时", "使"]);
}

#[test]
fn pinning_a_fuzzy_word_cannot_make_it_exact_or_learnable() {
    let mut engine = Engine::pinyin();
    engine.configure_pinyin(9, false, true);
    let original = spell(&mut engine, "si");
    assert_ne!(original[0], "是");
    press(&mut engine, Escape);
    engine.set_pinned(pinned("si", &["是"]));
    engine.set_learning(Some(Arc::new([("是".into(), 999)].into())), false);
    assert_eq!(spell(&mut engine, "si"), original);
    let mut page = press(&mut engine, PageDown);
    loop {
        if let Some(index) = page.candidates.iter().position(|word| word.text == "是") {
            assert_eq!(
                press(&mut engine, Digit(1 + index as u8)).commit.as_deref(),
                Some("是")
            );
            break;
        }
        assert!(page.page + 1 < page.pages);
        page = press(&mut engine, PageDown);
    }
    assert!(engine.take_selected_word().is_none());
}

#[test]
fn context_action_targets_a_page_row_not_a_rendered_or_fuzzy_candidate() {
    let mut e = Engine::pinyin();
    e.configure_pinyin(3, false, false);
    e.set_traditional(true);
    e.set_learning(Some(Arc::new([("时".into(), 7)].into())), true);
    assert_eq!(spell(&mut e, "shi")[1], "時");
    assert!(e.menu_target(0).is_none() && e.menu_target(4).is_none());
    let row = e.menu_target(2).unwrap();
    assert_eq!(
        (row.code, row.word, row.learned, row.pinned),
        ("shi", "时", true, false)
    );
    let page = press(&mut e, PageDown);
    let word = e.menu_target(2).unwrap().word.to_owned();
    let update = e
        .refresh_ranking(pinned("shi", &[&word]), Arc::default())
        .unwrap();
    assert_eq!(update.page, page.page);
    assert_eq!(update.preedit, "shi");
    assert!(update.commit.is_none());
    press(&mut e, PageUp);
    assert!(e.menu_target(1).unwrap().pinned);
    assert_eq!(e.menu_target(1).unwrap().word, word);
    press(&mut e, Escape);
    spell(&mut e, "v1");
    assert!(e.menu_target(1).is_none());
    press(&mut e, Escape);
    spell(&mut e, "iPhone");
    assert!(e.menu_target(1).is_none());
}

#[test]
fn traditional_output_and_pins_apply_to_raw_double_pinyin_keys() {
    let mut engine = Engine::pinyin();
    engine.set_shuangpin(graver_engine::ShuangpinScheme::preset("xiaohe"));
    engine.set_traditional(true);
    engine.set_pinned(pinned("ui", &["时", "事"]));
    engine.set_learning(Some(Arc::default()), true);
    assert_eq!(&spell(&mut engine, "ui")[..3], &["時", "事", "是"]);
    assert_eq!(press(&mut engine, Space).commit.as_deref(), Some("時"));
    assert_eq!(engine.take_selected_word().as_deref(), Some("时"));
}

#[test]
fn learning_window_is_inclusive_monotonic_and_expires_on_the_next_input() {
    let mut engine = Engine::pinyin();
    let base = Instant::now();
    for elapsed in [0, 2999, 3000, 3001, 5000] {
        engine.learned_at("时".into(), 23, base);
        let now = base + Duration::from_millis(elapsed);
        assert_eq!(
            engine.undo_learning_at(now),
            (elapsed <= 3000).then_some(("时".into(), 23))
        );
        assert_eq!(engine.undo_learning_at(now), None);
    }
    engine.learned_at("时".into(), 24, base + Duration::from_millis(1));
    assert!(engine.undo_learning_at(base).is_none());
    engine.learned_at("时".into(), 25, base);
    engine.handle(Input::Reset);
    assert!(!engine.can_undo_learning());
    engine.learned_at("时".into(), 26, base);
    press(&mut engine, Char('n'));
    assert!(engine.undo_learning_at(base).is_none());
}
