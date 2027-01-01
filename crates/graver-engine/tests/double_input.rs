use KeyKind::*;
use graver_engine::{
    Engine, FuzzyPairs, Input, KeyBindings, KeyEvent, KeyKind, PhraseBook, ShuangpinScheme, Update,
};
use std::sync::Arc;

fn press(e: &mut Engine, kind: KeyKind) -> Update {
    let update = e.handle(Input::Key(KeyEvent {
        kind,
        modifiers: Default::default(),
    }));
    assert!(update.consumed, "{kind:?} {update:?}");
    update
}

fn replay(e: &mut Engine, code: &str) -> Update {
    if !e.preedit().is_empty() {
        e.handle(Input::Reset);
    }
    let mut last = None;
    for (at, c) in code.char_indices() {
        let page = press(e, Char(c));
        assert!(page.commit.is_none());
        assert_eq!(page.preedit, &code[..=at]);
        assert_eq!(page.cursor, at + 1);
        last = Some(page);
    }
    last.unwrap()
}

#[test]
fn real_layouts_compose_sentences_and_only_consume_original_keys() {
    let mut engine = Engine::pinyin();
    for id in ["xiaohe", "ms2003", "ziranma", "sougou", "abc"] {
        let scheme = ShuangpinScheme::preset(id).unwrap();
        engine.set_shuangpin(Some(scheme.clone()));
        let ni = scheme.encode("ni").unwrap();
        let hao = scheme.encode("hao").unwrap();
        let code = format!("{ni}{hao}");
        assert!(!replay(&mut engine, &code[..1]).candidates.is_empty());
        assert!(
            replay(&mut engine, &code[..3])
                .candidates
                .iter()
                .any(|item| item.text == "你好")
        );
        let sentence = code.repeat(31);
        assert_eq!(
            replay(&mut engine, &sentence).candidates[0].text,
            "你好".repeat(31)
        );
        for _ in 0..2 {
            assert!(
                press(&mut engine, Digit(0))
                    .candidates
                    .iter()
                    .all(|word| word.text.chars().count() == 1)
            );
            press(&mut engine, Digit(1));
        }
        assert_eq!(
            press(&mut engine, Backspace).preedit,
            format!("你{}", &sentence[2..])
        );
        assert_eq!(press(&mut engine, Backspace).preedit, sentence);
        assert_eq!(press(&mut engine, Space).commit.unwrap(), "你好".repeat(31));
        replay(&mut engine, &format!("{ni}'{hao}"));
        press(&mut engine, Digit(0));
        assert_eq!(press(&mut engine, Digit(1)).preedit, format!("你{hao}"));
        assert_eq!(press(&mut engine, Backspace).preedit, format!("{ni}'{hao}"));
        assert_eq!(press(&mut engine, Char(']')).commit.as_deref(), Some("好"));
    }
}

#[test]
fn double_pinyin_syllable_boundaries_cannot_be_resegmented() {
    let mut engine = Engine::pinyin();
    for id in ["xiaohe", "ms2003", "ziranma", "sougou", "abc"] {
        let scheme = ShuangpinScheme::preset(id).unwrap();
        engine.set_shuangpin(Some(scheme.clone()));
        let xian = scheme.encode("xian").unwrap();
        let xi_an = format!(
            "{}{}",
            scheme.encode("xi").unwrap(),
            scheme.encode("an").unwrap()
        );
        let mut page = replay(&mut engine, xian);
        assert_eq!(page.candidates[0].text, "先");
        loop {
            assert!(page.candidates.iter().all(|item| item.text != "西安"));
            if page.page + 1 >= page.pages {
                break;
            }
            page = press(&mut engine, PageDown);
        }
        let page = replay(&mut engine, &xi_an);
        assert_eq!(page.candidates[0].text, "西安");
        assert_eq!(press(&mut engine, Space).commit.as_deref(), Some("西安"));
    }
}

#[test]
fn explicit_consonant_interjections_work_without_inventing_layout_keys() {
    for id in ["xiaohe", "ms2003", "ziranma", "sougou", "abc"] {
        let mut engine = Engine::pinyin();
        engine.set_shuangpin(ShuangpinScheme::preset(id));
        for (code, expected) in [
            ("m'", "呣"),
            ("n'", "嗯"),
            ("ng'", "嗯"),
            ("hm'", "噷"),
            ("hng'", "哼"),
        ] {
            assert_eq!(replay(&mut engine, code).candidates[0].text, expected);
            assert_eq!(press(&mut engine, Space).commit.as_deref(), Some(expected));
        }
    }
}

#[test]
fn complete_syllables_reach_the_correct_dictionary_reading_across_layouts() {
    let readings: std::collections::BTreeSet<_> = include_str!("../data/base.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t').map(|(code, _)| code))
        .filter(|code| !code.contains('\'') && code.bytes().all(|b| b.is_ascii_lowercase()))
        .collect();
    assert!(readings.len() >= 400);
    for id in ["xiaohe", "ms2003", "ziranma", "sougou", "abc"] {
        let mut engine = Engine::pinyin();
        let scheme = ShuangpinScheme::preset(id).unwrap();
        engine.set_shuangpin(Some(scheme.clone()));
        for &syllable in &readings {
            let code = match syllable {
                "m" | "n" | "ng" | "hm" | "hng" => format!("{syllable}'"),
                _ => scheme
                    .encode(syllable)
                    .unwrap_or_else(|| panic!("missing {id} {syllable}"))
                    .to_owned(),
            };
            let mut page = replay(&mut engine, &code);
            while !page
                .candidates
                .iter()
                .any(|item| item.comment.split('/').any(|part| part == syllable))
            {
                assert!(page.page + 1 < page.pages, "{id} {code} has no {syllable}");
                page = press(&mut engine, PageDown);
            }
        }
    }
}

#[test]
fn standard_xiaohe_and_word_final_alternatives_do_not_override_single_syllables() {
    let mut e = Engine::pinyin();
    e.set_shuangpin(ShuangpinScheme::preset("xiaohe"));
    for (code, word) in [
        ("nihc", "你好"),
        ("vsgo", "中国"),
        ("nihk", "你好"),
        ("vsgb", "中国"),
    ] {
        assert_eq!(replay(&mut e, code).candidates[0].text, word);
        assert_eq!(press(&mut e, Space).commit.as_deref(), Some(word));
    }
    assert_eq!(e.shuangpin().unwrap().decode("hk"), Some("huai"));
    assert!(
        replay(&mut e, "hk")
            .candidates
            .iter()
            .all(|word| word.comment == "huai")
    );
    replay(&mut e, "nihc");
    press(&mut e, Left);
    press(&mut e, Char('x'));
    assert_eq!(press(&mut e, Backspace).candidates[0].text, "你好");
    assert_eq!(press(&mut e, Enter).commit.as_deref(), Some("nihc"));
}

#[test]
fn decoded_phrases_and_fuzzy_words_never_learn_and_exact_words_do() {
    let mut e = Engine::pinyin();
    let scheme = ShuangpinScheme::preset("xiaohe").unwrap();
    e.set_shuangpin(Some(scheme.clone()));
    e.set_learning(Some(Arc::default()), false);
    e.set_phrases(Arc::new(
        PhraseBook::parse("nihao=1,欢迎\nnihc=2,您好").unwrap(),
    ));
    let page = replay(&mut e, "nihc");
    assert_eq!(page.candidates[0].text, "欢迎");
    assert_eq!(page.candidates[1].text, "您好");
    assert_eq!(press(&mut e, Digit(1)).commit.as_deref(), Some("欢迎"));
    assert_eq!(e.take_selected_word(), None);
    e.set_learning(Some(Arc::default()), false);
    e.set_fuzzy_pairs(FuzzyPairs {
        z_zh: true,
        ..Default::default()
    });
    let code = format!(
        "{}{}",
        scheme.encode("zong").unwrap(),
        scheme.encode("guo").unwrap()
    );
    let page = replay(&mut e, &code);
    let index = page
        .candidates
        .iter()
        .position(|item| item.text == "中国")
        .unwrap();
    assert_eq!(
        press(&mut e, Digit(index as u8 + 1)).commit.as_deref(),
        Some("中国")
    );
    assert_eq!(e.take_selected_word(), None);
    e.set_learning(Some(Arc::default()), false);
    let shi = scheme.encode("shi").unwrap();
    assert_eq!(replay(&mut e, shi).candidates[1].text, "时");
    press(&mut e, Digit(2));
    assert_eq!(e.take_selected_word().as_deref(), Some("时"));
    e.set_learning(Some(Arc::new([("时".into(), 7)].into())), false);
    assert_eq!(replay(&mut e, shi).candidates[0].text, "时");
}

#[test]
fn final_semicolon_and_custom_keys_are_not_punctuation_or_paging() {
    let mut e = Engine::pinyin();
    e.set_key_bindings(KeyBindings {
        second_third_semicolon_quote: true,
        ..Default::default()
    });
    e.set_shuangpin(ShuangpinScheme::preset("ms2003"));
    assert_eq!(replay(&mut e, "bzj;").candidates[0].text, "北京");
    assert_eq!(press(&mut e, Char('.')).commit.as_deref(), Some("北京。"));
    let source = ShuangpinScheme::preset("xiaohe")
        .unwrap()
        .source()
        .replace("initial n n", "initial n m")
        .replace("initial m m", "initial m n");
    e.set_shuangpin(Some(Arc::new(ShuangpinScheme::parse(&source).unwrap())));
    assert_eq!(replay(&mut e, "mihc").candidates[0].text, "你好");
    e.set_shuangpin(None);
    assert_eq!(press(&mut e, Space).commit.as_deref(), Some("你好"));
    e.set_shuangpin(None);
    assert_eq!(replay(&mut e, "nihao").candidates[0].text, "你好");
}
