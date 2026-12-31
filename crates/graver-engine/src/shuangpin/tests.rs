use super::*;
use std::collections::BTreeSet;

#[test]
fn all_dictionary_syllables_round_trip_in_every_layout_and_template() {
    // Derive the independent coverage and prefix-order oracle from the rows
    // actually used for conversion, not the decoder's own syllable table.
    let mut readings = BTreeMap::<&str, u64>::new();
    for line in include_str!("../../data/base.tsv").lines() {
        let mut cols = line.split('\t');
        let code = cols.next().unwrap();
        let freq = cols.nth(1).unwrap().parse::<u64>().unwrap();
        for part in code.split('\'') {
            *readings.entry(part).or_default() += freq;
        }
    }
    assert_eq!(readings.len(), 425);
    for (id, name) in PRESETS {
        let scheme = ShuangpinScheme::preset(id).unwrap();
        assert!(Arc::ptr_eq(&scheme, &ShuangpinScheme::preset(id).unwrap()));
        assert_eq!((scheme.id, scheme.name), (id, name));
        let copy = ShuangpinScheme::parse(&scheme.source()).unwrap();
        assert_eq!(copy.source(), scheme.source());
        assert_eq!(copy.id, "custom");

        let mut missing = BTreeSet::new();
        for &syllable in readings.keys() {
            let Some(pair) = scheme.encode(syllable) else {
                missing.insert(syllable);
                continue;
            };
            assert_eq!(copy.encode(syllable), Some(pair));
            assert!(matches!(pair.as_bytes(), [b'a'..=b'z', b'a'..=b'z' | b';']));
            assert!(
                scheme.decode(pair) == Some(syllable) || scheme.alternate(pair) == Some(syllable),
                "{id}: {syllable} -> {pair}"
            );
        }
        assert_eq!(
            missing,
            BTreeSet::from(["m", "n", "ng", "hm", "hng"]),
            "{id}"
        );
        let mut covered = BTreeSet::new();
        for first in 'a'..='z' {
            let prefix = scheme.prefixes(first);
            assert_eq!(prefix, copy.prefixes(first));
            assert!(prefix.is_sorted_by_key(|s| std::cmp::Reverse(readings[s])));
            for syllable in &prefix {
                assert!(covered.insert(*syllable));
                assert!(scheme.encode(syllable).unwrap().starts_with(first));
            }
            for second in ('a'..='z').chain([';']) {
                let pair = format!("{first}{second}");
                assert_eq!(copy.decode(&pair), scheme.decode(&pair));
                assert_eq!(copy.alternate(&pair), scheme.alternate(&pair));
                if let Some(syllable) = scheme.decode(&pair) {
                    assert!(prefix.contains(&syllable));
                }
            }
        }
        assert_eq!(covered.len(), 420, "{id}");
    }
}

#[test]
fn conventional_keyboard_examples_are_not_displaced_by_word_aliases() {
    for (id, nihao, zhongguo, beijing, shuangpin, nvlve, xian) in [
        ("xiaohe", "nihc", "vsgo", "bwjk", "ulpb", "nvlt", "xian"),
        ("ms2003", "nihk", "vsgo", "bzj;", "udpn", "nylv", "xioj"),
        ("ziranma", "nihk", "vsgo", "bzjy", "udpn", "nvlt", "xian"),
        ("sougou", "nihk", "vsgo", "bzj;", "udpn", "nylt", "xioj"),
        ("abc", "nihk", "asgo", "bqjy", "vtpc", "nvlm", "xioj"),
    ] {
        let scheme = ShuangpinScheme::preset(id).unwrap();
        for (code, expected) in [
            (nihao, ["ni", "hao"]),
            (zhongguo, ["zhong", "guo"]),
            (beijing, ["bei", "jing"]),
            (shuangpin, ["shuang", "pin"]),
            (nvlve, ["nv", "lve"]),
            (xian, ["xi", "an"]),
        ] {
            let pairs = [&code[..2], &code[2..]];
            assert_eq!(pairs.map(|p| scheme.decode(p).unwrap()), expected, "{id}");
            assert_eq!(expected.map(|s| scheme.encode(s).unwrap()), pairs, "{id}");
        }
        assert_eq!(scheme.decode("lo"), Some("luo"));
        assert_eq!(scheme.alternate("lo"), Some("lo"));
        assert_eq!(scheme.alternate("ni"), None);
    }
    let xiaohe = ShuangpinScheme::preset("xiaohe").unwrap();
    assert_eq!(xiaohe.decode("hk"), Some("huai"));
    assert_eq!(xiaohe.decode("gb"), None);
    let ms = ShuangpinScheme::preset("ms2003").unwrap();
    for (keys, reading) in [("lt", "lve"), ("nv", "nve"), ("jv", "jue"), ("yt", "yue")] {
        assert_eq!(ms.decode(keys), Some(reading));
    }
}

#[test]
fn zero_initials_and_umlaut_spellings_are_canonicalized() {
    let zeros = [
        "a", "ai", "an", "ang", "ao", "e", "ei", "en", "eng", "er", "o", "ou",
    ];
    for (id, _) in PRESETS {
        let scheme = ShuangpinScheme::preset(id).unwrap();
        let pairs = match id {
            "xiaohe" | "ziranma" => "aa ai an ah ao ee ei en eg er oo ou",
            "abc" => "oa ol oj oh ok oe oq of og or oo ob",
            _ => "oa ol oj oh ok oe oz of og or oo ob",
        };
        for (zero, pair) in zeros.into_iter().zip(pairs.split_ascii_whitespace()) {
            assert_eq!(scheme.encode(zero), Some(pair), "{id}: {zero}");
            assert_eq!(scheme.decode(pair), Some(zero));
        }
        let umlaut = if matches!(id, "ms2003" | "sougou") {
            'y'
        } else {
            'v'
        };
        for initial in ['j', 'q', 'x', 'y'] {
            let canonical = format!("{initial}u");
            let alias = format!("{initial}{umlaut}");
            assert_eq!(scheme.decode(&alias), Some(canonical.as_str()));
        }
        for (alias, canonical) in [
            ("lü", "lv"),
            ("nü", "nv"),
            ("lüe", "lve"),
            ("nüe", "nve"),
            ("nue", "nve"),
            ("lue", "lve"),
            ("ü", "yu"),
            ("v", "yu"),
            ("jü", "ju"),
            ("qve", "que"),
            ("xüan", "xuan"),
            ("yvn", "yun"),
        ] {
            let pair = scheme.encode(alias).unwrap();
            assert_eq!(scheme.decode(pair), Some(canonical), "{id}: {alias}");
        }
    }
}

#[test]
fn custom_layout_recompiles_all_three_kinds_of_bindings_without_changing_source() {
    let source = ShuangpinScheme::preset("xiaohe").unwrap().source();
    let source = source
        .replace("initial n n", "initial n m")
        .replace("initial m m", "initial m n")
        .replace("final ao c", "final ao ;")
        .replace("zero ai ai", "zero ai az")
        .replace("final v v", "final ü v")
        .replace("final ve t", "final üe t")
        .replace('\n', "\r\n");
    let source = format!("# 自定义测试\r\n\r\n{source}");
    let scheme = ShuangpinScheme::parse(&source).unwrap();
    assert_eq!(scheme.source(), source);
    assert_eq!(scheme.decode("mi"), Some("ni"));
    assert_eq!(scheme.decode("h;"), Some("hao"));
    assert_eq!(scheme.decode("hc"), None);
    assert_eq!(scheme.decode("az"), Some("ai"));
    assert_eq!(scheme.decode("ai"), None);
    assert!(scheme.prefixes('m').contains(&"ni"));

    let split = ShuangpinScheme::preset("xiaohe")
        .unwrap()
        .source()
        .replace("final o o", "final o ;");
    let split = ShuangpinScheme::parse(&split).unwrap();
    assert_eq!(split.decode("l;"), Some("lo"));
    assert_eq!(split.decode("lo"), Some("luo"));
    assert_eq!(split.alternate("lo"), None);
}

#[test]
fn every_binding_is_mandatory_and_must_be_unique() {
    let source = ShuangpinScheme::preset("xiaohe").unwrap().source();
    for rule in source.lines() {
        let deleted = source.replacen(&format!("{rule}\n"), "", 1);
        let duplicate = format!("{source}{rule}\n");
        assert!(
            ShuangpinScheme::parse(&deleted)
                .unwrap_err()
                .starts_with("缺少"),
            "{rule}"
        );
        assert!(
            ShuangpinScheme::parse(&duplicate)
                .unwrap_err()
                .ends_with("重复定义"),
            "{rule}"
        );
    }
}

#[test]
fn malformed_incomplete_and_colliding_layouts_are_rejected_without_echoing_input() {
    let source = ShuangpinScheme::preset("xiaohe").unwrap().source();
    for (from, to, error) in [
        ("initial zh v", "", "缺少声母：zh"),
        ("final ao c", "", "缺少韵母：ao"),
        ("zero ai ai", "", "缺少零声母：ai"),
    ] {
        assert_eq!(
            ShuangpinScheme::parse(&source.replace(from, to)).unwrap_err(),
            error
        );
    }
    for (from, to) in [
        ("initial n n", "initial n m"),
        ("final ao c", "final ao k"),
        ("zero ai ai", "zero ai ni"),
        ("zero ai ai", "zero ai an"),
    ] {
        let input = source.replace(from, to);
        let error = ShuangpinScheme::parse(&input).unwrap_err();
        assert!(error.starts_with("键位冲突："), "{error}");
        assert_eq!(ShuangpinScheme::parse(&input).unwrap_err(), error);
    }
    for (line, reason) in [
        ("initial b b\ninitial b b", "重复定义"),
        ("final v v\nfinal ü v", "重复定义"),
        ("zero ai ai\nzero ai ax", "重复定义"),
        ("# empty\ninitial secret x", "未知音素"),
        ("\nfinal a secret", "非法键位"),
        ("\ninitial ch ;", "非法键位"),
        ("\nzero an ;j", "非法键位"),
        ("\nzero an A1", "非法键位"),
        ("\nfinal ao ，", "非法键位"),
        ("\nzero ai ai secret", "格式错误"),
        ("\n#\0secret", "格式错误"),
        ("\nsecret zh v", "格式错误"),
    ] {
        assert_eq!(
            ShuangpinScheme::parse(line).unwrap_err(),
            format!("第 2 行：{reason}")
        );
    }
    let limit = format!(
        "{source}#{}",
        "x".repeat(MAX_SOURCE_BYTES - source.len() - 1)
    );
    assert!(ShuangpinScheme::parse(&limit).is_ok());
    assert_eq!(
        ShuangpinScheme::parse(&(limit + "x")).unwrap_err(),
        "双拼方案不能超过 16 KiB"
    );
}

#[test]
fn unknown_ids_and_non_keys_are_not_silently_normalized() {
    for id in ["", "custom", "XIAOHE", "not-a-scheme"] {
        assert!(ShuangpinScheme::preset(id).is_none());
    }
    let scheme = ShuangpinScheme::preset("ms2003").unwrap();
    for invalid in ["", "Z", "a", "abc", "A;", ";n", "n,", "ñ", "你好"] {
        assert_eq!(scheme.decode(invalid), None);
        assert_eq!(scheme.alternate(invalid), None);
    }
    for invalid in ['A', ';', '1', 'ü', '\0'] {
        assert!(scheme.prefixes(invalid).is_empty());
    }
    for invalid in ["", "zh", "NI", "ni'hao", "ne3", "bua", "üü", "guüo", "女"] {
        assert_eq!(scheme.encode(invalid), None);
    }
}
