use KeyKind::*;
use graver_engine::{
    Engine, Input, KeyBindings, KeyEvent, KeyKind, Modifiers, ShuangpinScheme, Update,
};
use std::sync::Arc;

fn press(e: &mut Engine, kind: KeyKind) -> Update {
    let update = e.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Modifiers::default(),
    }));
    assert!(update.consumed, "{kind:?} {update:?}");
    update
}

fn compose(e: &mut Engine, code: &str) -> Update {
    let mut page = None;
    for (i, ch) in code.char_indices() {
        let update = press(e, ch.to_digit(10).map_or(Char(ch), |n| Digit(n as u8)));
        assert_eq!(update.preedit, &code[..=i]);
        assert!(update.commit.is_none());
        page = Some(update);
    }
    page.unwrap()
}

#[test]
fn numbers_are_input_until_navigation_and_never_user_words() {
    let mut e = Engine::pinyin();
    e.set_key_bindings(KeyBindings {
        page_comma_period: true,
        ..Default::default()
    });
    for (code, first, second) in [
        ("v10050", "一万零五十", "壹万零伍拾"),
        (
            "v123.45",
            "人民币壹佰贰拾叁元肆角伍分",
            "壹佰贰拾叁元肆角伍分",
        ),
        ("v(12+3)*4/2", "30", "(12+3)*4/2=30"),
        ("v2024.2.29", "2024年2月29日", "二〇二四年二月二十九日"),
        ("v2026-12-31", "2026年12月31日", "二〇二六年十二月三十一日"),
        ("v12:30:05", "12时30分05秒", "十二时三十分零五秒"),
    ] {
        e.set_learning(Some(Arc::default()), false);
        let page = compose(&mut e, code);
        assert!(e.in_v_mode() && !e.number_select());
        assert_eq!(page.candidates[0].text, first);
        assert_eq!(page.candidates[1].text, second);
        assert_eq!(press(&mut e, Space).commit.as_deref(), Some(first));
        assert!(e.take_selected_word().is_none());
        assert!(!e.in_v_mode());
        compose(&mut e, code);
        press(&mut e, Down);
        assert!(e.number_select());
        assert_eq!(press(&mut e, Digit(2)).commit.as_deref(), Some(second));
        assert!(!e.number_select());
    }
}

#[test]
fn all_symbol_groups_are_selectable_on_the_first_and_next_page() {
    let mut e = Engine::pinyin();
    for (group, symbol) in ["、", "①", "±", "℃", "α", "→", "─", "○", "※"]
        .iter()
        .enumerate()
    {
        let code = format!("v{}", group + 1);
        let first = compose(&mut e, &code);
        assert_eq!(&first.candidates[0].text, symbol);
        assert!(first.pages > 1);
        assert_eq!(press(&mut e, Choose(1)).commit.as_deref(), Some(*symbol));
        compose(&mut e, &code);
        let next = press(&mut e, PageDown);
        assert_eq!(next.page, 1);
        assert_eq!(
            press(&mut e, Digit(1)).commit.as_ref(),
            Some(&next.candidates[0].text)
        );
    }
}

#[test]
fn invalid_tools_remain_editable_without_forcing_literal_or_stale_commits() {
    let mut e = Engine::pinyin();
    for code in ["v2025.2.29", "v2026.13.1", "v1/0", "v(1+2", "v25:00"] {
        assert!(compose(&mut e, code).candidates.is_empty());
        let page = press(&mut e, Space);
        assert_eq!(page.preedit, code);
        assert!(page.commit.is_none());
        press(&mut e, Escape);
    }
    compose(&mut e, "v2025.2.29");
    press(&mut e, Backspace);
    assert_eq!(press(&mut e, Digit(8)).candidates[0].text, "2025年2月28日");
    assert_eq!(press(&mut e, Enter).commit.as_deref(), Some("v2025.2.28"));
    compose(&mut e, "v12");
    press(&mut e, Left);
    assert_eq!(press(&mut e, Char('+')).candidates[0].text, "3");
    press(&mut e, Escape);
    for code in ["lv", "nv", "jue"] {
        assert!(!compose(&mut e, code).candidates.is_empty());
        assert!(!e.in_v_mode());
        press(&mut e, Escape);
    }
    e.set_shuangpin(ShuangpinScheme::preset("xiaohe"));
    assert_eq!(compose(&mut e, "vsgb").candidates[0].text, "中国");
    assert!(!e.in_v_mode());
}

#[test]
fn an_overlong_calculation_cannot_commit_a_truncated_result() {
    let mut engine = Engine::pinyin();
    let valid = format!("v{}1+1", "0".repeat(graver_engine::v_mode::MAX_PAYLOAD - 3));
    assert_eq!(compose(&mut engine, &valid).candidates[0].text, "2");
    let overflow = press(&mut engine, Digit(2));
    assert!(overflow.candidates.is_empty());
    for _ in 0..1024 {
        let update = press(&mut engine, Digit(0));
        assert_eq!(update.preedit, overflow.preedit);
        assert!(update.candidates.is_empty());
    }
    assert!(press(&mut engine, Space).commit.is_none());
    assert_eq!(press(&mut engine, Backspace).candidates[0].text, "2");
    assert_eq!(press(&mut engine, Space).commit.as_deref(), Some("2"));
}

#[test]
fn category_overlays_support_double_pinyin_without_changing_learning_or_base() {
    let mut e = Engine::pinyin();
    let overlay = Arc::new(
        [(
            "nihao".to_owned(),
            vec!["拟好专词".to_owned(), "你好".to_owned()],
        )]
        .into(),
    );
    for (scheme, code) in [(None, "nihao"), (ShuangpinScheme::preset("xiaohe"), "nihc")] {
        e.set_shuangpin(scheme);
        e.set_dictionaries(Arc::clone(&overlay));
        e.set_learning(Some(Arc::default()), false);
        let page = compose(&mut e, code);
        assert_eq!(page.candidates[0].text, "拟好专词");
        assert_eq!(
            page.candidates.iter().filter(|c| c.text == "你好").count(),
            1
        );
        e.set_dictionaries(Arc::default());
        assert_eq!(press(&mut e, Space).commit.as_deref(), Some("拟好专词"));
        assert!(e.take_selected_word().is_none());
        e.set_dictionaries(Arc::default());
        assert_eq!(compose(&mut e, code).candidates[0].text, "你好");
        press(&mut e, Escape);
    }
}
