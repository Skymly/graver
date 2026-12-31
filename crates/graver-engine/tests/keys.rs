use KeyKind::*;
use graver_engine::{Engine, Input, KeyBindings, KeyEvent, KeyKind, Modifiers, Update};

fn send(engine: &mut Engine, kind: KeyKind, modifiers: Modifiers) -> Update {
    engine.handle(Input::Key(KeyEvent { kind, modifiers }))
}

fn press(engine: &mut Engine, kind: KeyKind) -> Update {
    send(engine, kind, Modifiers::default())
}

fn compose(engine: &mut Engine, code: &str) -> Update {
    let mut page = engine.handle(Input::Reset);
    for ch in code.chars() {
        page = press(engine, Char(ch));
        assert!(page.consumed && page.commit.is_none());
    }
    page
}

#[test]
fn physical_paging_switches_are_independent_of_panel_actions() {
    let mut e = Engine::pinyin();
    for bits in 0..32 {
        let keys = KeyBindings {
            page_pgup_pgdn: bits & 1 != 0,
            page_minus_equal: bits & 2 != 0,
            page_comma_period: bits & 4 != 0,
            page_brackets: bits & 8 != 0,
            page_tab: bits & 16 != 0,
            bracket_select: false,
            ..Default::default()
        };
        e.set_key_bindings(keys);
        for (enabled, prev, next, literal) in [
            (keys.page_pgup_pgdn, PageUp, PageDown, None),
            (keys.page_minus_equal, Char('-'), Char('='), Some("是=")),
            (keys.page_comma_period, Char(','), Char('.'), Some("是。")),
            (keys.page_brackets, Char('['), Char(']'), Some("是】")),
            (keys.page_tab, Tab, Tab, None),
            (true, PanelPageUp, PanelPageDown, None),
        ] {
            let initial = compose(&mut e, "shi");
            let page = press(&mut e, next);
            if enabled {
                assert_eq!(page.page, 1);
                let back = send(
                    &mut e,
                    prev,
                    Modifiers {
                        shift: prev == Tab,
                        ..Default::default()
                    },
                );
                assert_eq!(back, initial);
            } else if let Some(text) = literal {
                assert_eq!(page.commit.as_deref(), Some(text));
            } else {
                assert!(!page.consumed);
                assert_eq!(page.candidates, initial.candidates);
                assert_eq!(page.preedit, "shi");
            }
        }
    }
}

#[test]
fn second_third_are_page_relative_and_short_pages_stay_editable() {
    let mut e = Engine::pinyin();
    e.set_key_bindings(KeyBindings {
        second_third_semicolon_quote: true,
        ..Default::default()
    });
    for (ch, index) in [(';', 1), ('\'', 2)] {
        compose(&mut e, "shi");
        let page = press(&mut e, PageDown);
        press(&mut e, Down);
        assert_eq!(
            press(&mut e, Char(ch)).commit.as_ref(),
            Some(&page.candidates[index].text)
        );
        let short = compose(&mut e, "iPhone");
        assert_eq!(short.candidates.len(), 1);
        assert_eq!(press(&mut e, Char(ch)), short);
        assert_eq!(press(&mut e, Space).commit.as_deref(), Some("iPhone"));
    }
    e.set_key_bindings(KeyBindings::default());
    assert_eq!(compose(&mut e, "xi'an").candidates[0].text, "西安");
    assert_eq!(press(&mut e, Char(';')).selected, 1);
}

#[test]
fn third_on_two_candidates_cannot_select_the_highlight_or_wrap() {
    let mut engine = Engine::pinyin();
    engine.set_key_bindings(KeyBindings {
        second_third_semicolon_quote: true,
        ..Default::default()
    });
    let phrases = graver_engine::PhraseBook::parse("iiii=1,甲\niiii=2,乙").unwrap();
    engine.set_phrases(std::sync::Arc::new(phrases));
    let page = compose(&mut engine, "iiii");
    assert_eq!(page.candidates.len(), 2);
    let highlight = press(&mut engine, Down);
    assert_eq!(highlight.selected, 1);
    assert_eq!(press(&mut engine, Char('\'')), highlight);
    assert_eq!(press(&mut engine, Char(';')).commit.as_deref(), Some("乙"));
}

#[test]
fn shortcuts_never_override_modifiers_or_an_active_address() {
    let mut e = Engine::pinyin();
    e.set_key_bindings(KeyBindings {
        page_comma_period: true,
        page_brackets: true,
        bracket_select: false,
        second_third_semicolon_quote: true,
        page_tab: true,
        ..Default::default()
    });
    let initial = compose(&mut e, "shi");
    for kind in [
        Tab,
        PageDown,
        Char(';'),
        Char('\''),
        Char(']'),
        Char('='),
        Char('.'),
    ] {
        for (ctrl, alt) in [(true, false), (false, true), (true, true)] {
            let update = send(
                &mut e,
                kind,
                Modifiers {
                    ctrl,
                    alt,
                    shift: false,
                },
            );
            assert_eq!(
                update,
                Update {
                    consumed: false,
                    ..initial.clone()
                }
            );
        }
    }
    let url = "www.example.org/path?a=b-1;z";
    assert_eq!(compose(&mut e, url).preedit, url);
    assert_eq!(press(&mut e, Space).commit.as_deref(), Some(url));
    assert_eq!(press(&mut e, Char('.')).commit.as_deref(), Some("。"));
}
