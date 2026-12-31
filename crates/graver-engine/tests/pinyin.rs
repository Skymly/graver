use graver_engine::{Engine, Input, KeyEvent, KeyKind, Modifiers, PhraseBook, Punctuation, Update};
use std::sync::Arc;

fn press(engine: &mut Engine, kind: KeyKind) -> Update {
    engine.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Modifiers::default(),
    }))
}

fn type_code(engine: &mut Engine, code: &str) -> Update {
    code.chars().fold(engine.handle(Input::Reset), |_, ch| {
        press(engine, KeyKind::Char(ch))
    })
}

fn expect_commit(engine: &mut Engine, kind: KeyKind, text: &str, back: usize) {
    let result = press(engine, kind);
    assert!(result.consumed, "{kind:?}");
    assert_eq!(result.commit.as_deref(), Some(text), "{kind:?}");
    assert_eq!(result.commit_cursor_back, back, "{kind:?}");
    assert!(result.preedit.is_empty() && result.candidates.is_empty());
    assert_eq!(result.cursor, 0);
}

fn expect_passthrough(engine: &mut Engine, kind: KeyKind) {
    let result = press(engine, kind);
    assert!(!result.consumed && result.commit.is_none(), "{kind:?}");
    assert_eq!(result.commit_cursor_back, 0);
    assert!(result.preedit.is_empty());
}

#[test]
fn exact_shi_candidates_stay_ahead_of_fuzzy_alternatives() {
    let mut engine = Engine::pinyin();
    engine.configure_pinyin(9, false, false);
    let baseline = type_code(&mut engine, "shi");
    assert_eq!(baseline.candidates[1].text, "时");
    engine.configure_pinyin(9, true, true);
    let page = type_code(&mut engine, "shi");
    assert_eq!(page.candidates, baseline.candidates);
    assert_eq!(
        press(&mut engine, KeyKind::Digit(2)).commit.as_deref(),
        Some("时")
    );
    for (code, target) in [("gognping", "公平"), ("zongguo", "中国")] {
        assert!(
            type_code(&mut engine, code)
                .candidates
                .iter()
                .any(|c| c.text == target)
        );
    }
}

#[test]
fn nihao_shows_candidates_at_each_step_then_commits_once() {
    let mut engine = Engine::pinyin();
    for (i, ch) in "nihao".char_indices() {
        let update = press(&mut engine, KeyKind::Char(ch));
        assert_eq!(update.preedit, &"nihao"[..=i]);
        assert!(update.consumed && update.commit.is_none());
        assert!(!update.candidates.is_empty());
        assert_eq!(update.selected, 0);
        if i == 4 {
            assert_eq!(update.candidates[0].text, "你好");
        }
    }
    let result = press(&mut engine, KeyKind::Space);
    assert_eq!(result.commit.as_deref(), Some("你好"));
    assert!(result.preedit.is_empty() && result.candidates.is_empty());
    assert!(!press(&mut engine, KeyKind::Space).consumed);
}

#[test]
fn everyday_phrases_and_ambiguous_boundaries() {
    let mut engine = Engine::pinyin();
    for (code, target) in [
        ("zhongguo", "中国"),
        ("shurufa", "输入法"),
        ("woaini", "我爱你"),
        ("jintiantianqihenhao", "今天天气很好"),
        ("zhonghuarenmingongheguo", "中华人民共和国"),
        ("xi'an", "西安"),
        ("chongqing", "重庆"),
        ("yinhang", "银行"),
    ] {
        let result = type_code(&mut engine, code);
        assert_eq!(result.candidates[0].text, target, "{code}");
    }
    for (code, target) in [
        ("an", "安"),
        ("nh", "你好"),
        ("zg", "中国"),
        ("nih", "你好"),
        ("lv", "旅"),
    ] {
        let result = type_code(&mut engine, code);
        assert!(
            result.candidates.iter().any(|c| c.text == target),
            "{code}: {:?}",
            result.candidates
        );
    }
}

#[test]
fn unfinished_syllables_offer_whole_words_without_crossing_manual_boundaries() {
    let mut engine = Engine::pinyin();
    for (code, target, reading) in [
        ("shuruf", "输入法", "shu'ru'fa"),
        ("bei'jing'dax", "北京大学", "bei'jing'da'xue"),
        ("ni'ha", "你好", "ni'hao"),
        ("xi'a", "西安", "xi'an"),
        (
            "zhonghuarenmingongh",
            "中华人民共和国",
            "zhong'hua'ren'min'gong'he'guo",
        ),
    ] {
        let page = type_code(&mut engine, code);
        assert_eq!(page.preedit, code);
        let position = page
            .candidates
            .iter()
            .position(|c| c.text == target && c.comment == reading)
            .unwrap_or_else(|| panic!("{code}: {:?}", page.candidates));
        let selected = press(&mut engine, KeyKind::Digit(position as u8 + 1));
        assert_eq!(selected.commit.as_deref(), Some(target));
        assert!(selected.preedit.is_empty());
    }
    let invalid = type_code(&mut engine, "sh'uruf");
    assert!(!invalid.candidates.iter().any(|c| c.text == "输入法"));
    assert_eq!(type_code(&mut engine, "xian").candidates[0].text, "先");
    assert_eq!(type_code(&mut engine, "xi'an").candidates[0].text, "西安");
    assert_eq!(type_code(&mut engine, "shuru").candidates[0].text, "输入");
}

#[test]
fn edit_select_undo_and_page() {
    let mut e = Engine::pinyin();
    type_code(&mut e, "niho");
    assert_eq!(press(&mut e, KeyKind::Left).cursor, 3);
    let update = press(&mut e, KeyKind::Char('a'));
    assert_eq!(update.preedit, "nihao");
    let first = update
        .candidates
        .iter()
        .position(|w| w.text == "你")
        .unwrap();
    let part = press(&mut e, KeyKind::Digit(first as u8 + 1));
    assert_eq!(part.preedit, "你hao");
    assert!(part.commit.is_none());
    assert_eq!(press(&mut e, KeyKind::Backspace).preedit, "nihao");
    assert!(press(&mut e, KeyKind::Escape).preedit.is_empty());
    let page = type_code(&mut e, "shi");
    assert_eq!(page.candidates.len(), 5);
    assert!(page.pages > 1);
    assert_eq!(press(&mut e, KeyKind::PageUp).page, 0);
    let next = press(&mut e, KeyKind::PageDown);
    assert_eq!(next.page, 1);
    assert_eq!(press(&mut e, KeyKind::Down).selected, 1);
    assert_eq!(
        press(&mut e, KeyKind::Space).commit.as_ref(),
        Some(&next.candidates[1].text)
    );
    type_code(&mut e, "nihao");
    assert_eq!(
        press(&mut e, KeyKind::Enter).commit.as_deref(),
        Some("nihao")
    );
}

#[test]
fn single_character_page_keeps_the_rest_of_the_code() {
    let mut engine = Engine::pinyin();
    assert!(!press(&mut engine, KeyKind::Digit(0)).consumed);
    let words = type_code(&mut engine, "yy");
    assert!(words.candidates[0].text.chars().count() > 1);
    let singles = press(&mut engine, KeyKind::Digit(0));
    assert!(singles.consumed && singles.pages > 1);
    assert_eq!(singles.preedit, "yy");
    assert!(
        singles
            .candidates
            .iter()
            .all(|c| c.text.chars().count() == 1)
    );
    let next = press(&mut engine, KeyKind::PageDown);
    assert_eq!(next.page, 1);
    assert_eq!(
        press(&mut engine, KeyKind::Digit(0)).candidates,
        words.candidates
    );
    type_code(&mut engine, "ni'hao");
    assert_eq!(
        press(&mut engine, KeyKind::Digit(0)).candidates[0].text,
        "你"
    );
    assert_eq!(press(&mut engine, KeyKind::Digit(1)).preedit, "你hao");
    assert_eq!(
        press(&mut engine, KeyKind::Space).commit.as_deref(),
        Some("你好")
    );
}

#[test]
fn brackets_extract_one_character_from_the_highlighted_word() {
    let mut e = Engine::pinyin();
    expect_commit(&mut e, KeyKind::Char('['), "【", 0);
    for (ch, expected) in [('[', "瘫"), (']', "痪")] {
        let update = type_code(&mut e, "tanhuan");
        assert_eq!(update.candidates[0].text, "瘫痪");
        assert_eq!(
            press(&mut e, KeyKind::Char(ch)).commit.as_deref(),
            Some(expected)
        );
    }
    type_code(&mut e, "tanhuan");
    press(&mut e, KeyKind::Down);
    assert_eq!(
        press(&mut e, KeyKind::Char(']')).commit.as_deref(),
        Some("缓")
    );
}

#[test]
fn idle_chinese_punctuation_only_maps_the_supported_symbols() {
    let mut e = Engine::pinyin();
    for (ch, mark) in [
        (',', "，"),
        ('.', "。"),
        ('?', "？"),
        ('!', "！"),
        (':', "："),
        (';', "；"),
        ('"', "“"),
        ('\'', "‘"),
        ('\'', "’"),
        ('"', "”"),
        ('(', "（"),
        (')', "）"),
        ('[', "【"),
        (']', "】"),
        ('<', "《"),
        ('>', "》"),
        ('《', "《"),
        ('》', "》"),
        ('\\', "、"),
        ('^', "……"),
        ('_', "——"),
        ('~', "～"),
        ('$', "￥"),
    ] {
        expect_commit(&mut e, KeyKind::Char(ch), mark, 0);
    }
    for ch in "#%&*+-/=@`{|} A\t。".chars() {
        expect_passthrough(&mut e, KeyKind::Char(ch));
    }
}

#[test]
fn quotes_survive_commits_and_unchanged_options_but_not_reset_or_mode_changes() {
    let mut e = Engine::pinyin();
    expect_commit(&mut e, KeyKind::Char('"'), "“", 0);
    e.set_punctuation(Punctuation::default());
    for ch in "nihao".chars() {
        press(&mut e, KeyKind::Char(ch));
    }
    expect_commit(&mut e, KeyKind::Char('"'), "你好”", 0);
    expect_commit(&mut e, KeyKind::Char('\''), "‘", 0);
    for ch in "xi'an".chars() {
        press(&mut e, KeyKind::Char(ch));
    }
    expect_commit(&mut e, KeyKind::Space, "西安", 0);
    e.set_punctuation(Punctuation::default());
    expect_commit(&mut e, KeyKind::Char('\''), "’", 0);

    for reset in [true, false] {
        expect_commit(&mut e, KeyKind::Char('"'), "“", 0);
        expect_commit(&mut e, KeyKind::Char('\''), "‘", 0);
        if reset {
            e.handle(Input::Reset);
        } else {
            e.set_punctuation(Punctuation {
                chinese_punctuation: false,
                ..Punctuation::default()
            });
            e.set_punctuation(Punctuation::default());
        }
    }
    expect_commit(&mut e, KeyKind::Char('"'), "“", 0);
    expect_commit(&mut e, KeyKind::Char('\''), "‘", 0);
}

#[test]
fn decimal_points_and_time_colons_require_an_immediately_preceding_idle_digit() {
    let mut e = Engine::pinyin();
    for (input, digit_keys) in [("3.14", true), ("12:30", false)] {
        let mut text = String::new();
        for ch in input.chars() {
            e.set_punctuation(Punctuation::default());
            if ch.is_ascii_digit() {
                let kind = if digit_keys {
                    KeyKind::Digit(ch as u8 - b'0')
                } else {
                    KeyKind::Char(ch)
                };
                expect_passthrough(&mut e, kind);
                text.push(ch);
            } else {
                let mark = press(&mut e, KeyKind::Char(ch));
                assert!(mark.consumed);
                assert_eq!(mark.commit_cursor_back, 0);
                text.push_str(&mark.commit.unwrap());
            }
        }
        assert_eq!(text, input);
    }

    expect_commit(&mut e, KeyKind::Char('.'), ".", 0);
    expect_commit(&mut e, KeyKind::Char('.'), "。", 0);
    for interrupt in [
        KeyKind::Space,
        KeyKind::Left,
        KeyKind::Char('/'),
        KeyKind::Digit(10),
    ] {
        expect_passthrough(&mut e, KeyKind::Digit(1));
        expect_passthrough(&mut e, interrupt);
        expect_commit(&mut e, KeyKind::Char(':'), "：", 0);
    }
    expect_passthrough(&mut e, KeyKind::Char('9'));
    e.handle(Input::Reset);
    expect_commit(&mut e, KeyKind::Char('.'), "。", 0);
    expect_passthrough(&mut e, KeyKind::Digit(2));
    for ch in "nihao".chars() {
        press(&mut e, KeyKind::Char(ch));
    }
    expect_commit(&mut e, KeyKind::Digit(1), "你好", 0);
    expect_commit(&mut e, KeyKind::Char('.'), "。", 0);
}

#[test]
fn full_width_maps_all_printable_ascii_before_pinyin_or_chinese_punctuation() {
    let mut e = Engine::pinyin();
    e.set_punctuation(Punctuation {
        full_width: true,
        ..Punctuation::default()
    });
    expect_commit(&mut e, KeyKind::Space, "\u{3000}", 0);
    expect_commit(&mut e, KeyKind::Char(' '), "\u{3000}", 0);
    for (ch, full) in ('!'..='~').zip('\u{ff01}'..='\u{ff5e}') {
        expect_commit(&mut e, KeyKind::Char(ch), &full.to_string(), 0);
    }
    for (n, full) in "０１２３４５６７８９".chars().enumerate() {
        expect_commit(&mut e, KeyKind::Digit(n as u8), &full.to_string(), 0);
    }
    expect_commit(&mut e, KeyKind::Char('.'), "．", 0);
    for kind in [
        KeyKind::Digit(10),
        KeyKind::Char('\t'),
        KeyKind::Char('\x7f'),
        KeyKind::Char('你'),
    ] {
        expect_passthrough(&mut e, kind);
    }
}

#[test]
fn only_auto_pairs_move_the_commit_cursor_back_one_utf16_unit() {
    let mut e = Engine::pinyin();
    e.set_punctuation(Punctuation {
        auto_pair_punctuation: true,
        ..Punctuation::default()
    });
    for (ch, pair) in [
        ('(', "（）"),
        ('[', "【】"),
        ('<', "《》"),
        ('《', "《》"),
        ('"', "“”"),
        ('\'', "‘’"),
    ] {
        expect_commit(&mut e, KeyKind::Char(ch), pair, 1);
    }
    for (ch, text) in [
        (')', "）"),
        (']', "】"),
        ('>', "》"),
        ('》', "》"),
        ('^', "……"),
        ('_', "——"),
    ] {
        expect_commit(&mut e, KeyKind::Char(ch), text, 0);
    }
    expect_passthrough(&mut e, KeyKind::Char('{'));
    type_code(&mut e, "nihao");
    expect_commit(&mut e, KeyKind::Char('('), "你好（）", 1);
    e.set_phrases(Arc::new(PhraseBook::parse("a=1,\u{20000}").unwrap()));
    type_code(&mut e, "a");
    expect_commit(&mut e, KeyKind::Char('"'), "\u{20000}“”", 1);

    e.set_punctuation(Punctuation {
        chinese_punctuation: false,
        full_width: true,
        auto_pair_punctuation: true,
    });
    for (ch, pair) in [
        ('(', "（）"),
        ('[', "［］"),
        ('{', "｛｝"),
        ('<', "＜＞"),
        ('《', "《》"),
        ('"', "＂＂"),
        ('\'', "＇＇"),
    ] {
        expect_commit(&mut e, KeyKind::Char(ch), pair, 1);
    }
    expect_commit(&mut e, KeyKind::Char(']'), "］", 0);
}

#[test]
fn disabled_punctuation_passes_idle_keys_and_appends_literal_symbols_to_the_highlight() {
    let mut e = Engine::pinyin();
    e.set_punctuation(Punctuation {
        chinese_punctuation: false,
        full_width: false,
        auto_pair_punctuation: true,
    });
    for ch in ('!'..='~').filter(char::is_ascii_punctuation) {
        expect_passthrough(&mut e, KeyKind::Char(ch));
        if !matches!(ch, ';' | '-' | '=' | '[' | ']' | '\'' | '@') {
            type_code(&mut e, "nihao");
            expect_commit(&mut e, KeyKind::Char(ch), &format!("你好{ch}"), 0);
        }
    }
    expect_passthrough(&mut e, KeyKind::Char('《'));
    expect_passthrough(&mut e, KeyKind::Digit(3));
    expect_passthrough(&mut e, KeyKind::Char('.'));
}

#[test]
fn punctuation_commits_the_highlight_and_keeps_unused_code_without_learning() {
    let mut e = Engine::pinyin();
    for (code, expected) in [("nihao", "你好。"), ("i", "i。")] {
        type_code(&mut e, code);
        expect_commit(&mut e, KeyKind::Char('.'), expected, 0);
    }

    for (key, expected, learned) in [
        (KeyKind::Char('?'), "时？", None),
        (KeyKind::Space, "时", Some("时")),
    ] {
        e.set_learning(Some(Arc::default()), false);
        for ch in "shi;".chars() {
            press(&mut e, KeyKind::Char(ch));
        }
        expect_commit(&mut e, key, expected, 0);
        assert_eq!(e.take_selected_word().as_deref(), learned);
    }

    type_code(&mut e, "ni'hao'ma");
    press(&mut e, KeyKind::Digit(0));
    assert_eq!(press(&mut e, KeyKind::Digit(1)).preedit, "你hao'ma");
    press(&mut e, KeyKind::Digit(0));
    expect_commit(&mut e, KeyKind::Char('!'), "你好ma！", 0);
}

#[test]
fn punctuation_keeps_the_confirmed_segment_after_deleting_the_last_letter() {
    let mut e = Engine::pinyin();
    type_code(&mut e, "ni'a");
    press(&mut e, KeyKind::Digit(0));
    assert_eq!(press(&mut e, KeyKind::Digit(1)).preedit, "你a");
    press(&mut e, KeyKind::Left);
    assert_eq!(press(&mut e, KeyKind::Delete).preedit, "你");
    expect_commit(&mut e, KeyKind::Char('.'), "你。", 0);
}

#[test]
fn raw_punctuation_shortcuts_still_navigate_and_edit_the_code() {
    let mut e = Engine::pinyin();
    let first = type_code(&mut e, "shi");
    assert_eq!(press(&mut e, KeyKind::Char('-')), first);
    let next = press(&mut e, KeyKind::Char('='));
    assert_eq!(next.page, 1);
    assert_eq!(press(&mut e, KeyKind::Char(';')).selected, 1);
    assert_eq!(press(&mut e, KeyKind::Char('-')), first);
    press(&mut e, KeyKind::Char('='));
    press(&mut e, KeyKind::Char(';'));
    expect_commit(
        &mut e,
        KeyKind::Char('!'),
        &format!("{}！", next.candidates[1].text),
        0,
    );
    assert_eq!(type_code(&mut e, "xi'an").preedit, "xi'an");
    type_code(&mut e, "ni");
    press(&mut e, KeyKind::Left);
    press(&mut e, KeyKind::Left);
    expect_commit(&mut e, KeyKind::Char('\''), "ni'", 0);
}

#[test]
fn phrases_are_ranked_without_duplicates_and_remain_literal_on_enter() {
    let mut e = Engine::pinyin();
    let source = "nh=2,您好，欢迎！\nnh=1,你好\nnh=1,你好\naddr=1,user@example.org";
    e.set_phrases(Arc::new(PhraseBook::parse(source).unwrap()));
    let page = type_code(&mut e, "nh");
    assert_eq!(page.candidates[0].text, "你好");
    assert_eq!(page.candidates[1].text, "您好，欢迎！");
    assert_eq!(
        page.candidates.iter().filter(|c| c.text == "你好").count(),
        1
    );
    assert_eq!(
        press(&mut e, KeyKind::Digit(2)).commit.as_deref(),
        Some("您好，欢迎！")
    );
    assert_eq!(
        type_code(&mut e, "addr").candidates[0].text,
        "user@example.org"
    );
    assert_eq!(
        press(&mut e, KeyKind::Enter).commit.as_deref(),
        Some("addr")
    );
    for invalid in [
        "nh=1,你好\nnh=1,您好",
        "nh=2,欢迎\nnh=4,欢迎",
        "n=0,zero",
        "N=3,test",
        "nh=1,\u{0}",
    ] {
        assert!(PhraseBook::parse(invalid).is_err(), "{invalid:?}");
    }
}
