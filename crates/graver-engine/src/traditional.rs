//! Offline conversion of display and commit text, not dictionary or learning keys.

use std::{cmp::Reverse, collections::HashMap, sync::LazyLock};

const CHARACTERS: &str = include_str!("../data/traditional-chars.txt");
const PHRASES: &str = include_str!("../data/traditional-phrases.txt");

fn entries(data: &str) -> impl Iterator<Item = &str> {
    data.lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_ascii_whitespace)
}

static CHAR_MAP: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
    entries(CHARACTERS)
        .map(|pair| {
            let mut chars = pair.chars();
            (chars.next().unwrap(), chars.next().unwrap())
        })
        .collect()
});

type Phrase = (&'static str, &'static str);

static WORDS: LazyLock<HashMap<char, Vec<Phrase>>> = LazyLock::new(|| {
    let mut words = HashMap::<_, Vec<_>>::new();
    for pair in entries(PHRASES) {
        let (word, replacement) = pair.split_once('=').unwrap();
        words
            .entry(word.chars().next().unwrap())
            .or_default()
            .push((word, replacement));
    }
    for group in words.values_mut() {
        group.sort_unstable_by_key(|(word, _)| Reverse(word.len()));
    }
    words
});

/// Convert simplified Han text to traditional forms. Every mapped scalar
/// retains its UTF-16 width so selection and caret offsets stay valid.
pub fn convert(mut text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut output = String::with_capacity(text.len());
    while let Some(ch) = text.chars().next() {
        if let Some(&(word, replacement)) = WORDS
            .get(&ch)
            .and_then(|group| group.iter().find(|(word, _)| text.starts_with(word)))
        {
            output.push_str(replacement);
            text = &text[word.len()..];
        } else {
            output.push(CHAR_MAP.get(&ch).copied().unwrap_or(ch));
            text = &text[ch.len_utf8()..];
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn unmapped_phrases_fall_back_to_common_single_characters() {
        for (simplified, traditional) in [
            ("时", "時"),
            ("国", "國"),
            ("中国", "中國"),
            ("发", "發"),
            ("后", "後"),
            ("汉字输入法", "漢字輸入法"),
            ("简体与繁体转换", "簡體與繁體轉換"),
            ("台湾龙马风云", "臺灣龍馬風雲"),
            ("这台电脑的键盘", "這臺電腦的鍵盤"),
            ("网络、程序设计与开发", "網絡、程序設計與開發"),
            ("时间、学习、欢迎阅读", "時間、學習、歡迎閱讀"),
        ] {
            assert_eq!(convert(simplified), traditional);
        }
    }

    #[test]
    fn disambiguates_words_in_continuous_text() {
        assert_eq!(convert("皇后发现后面的头发干燥"), "皇后發現後面的頭髮乾燥");
        assert_eq!(convert("干活、面条和软件"), "幹活、麵條和軟件");
        assert_eq!(
            convert("头发发现干燥干活皇后后面面条软件"),
            "頭髮發現乾燥幹活皇后後面麵條軟件"
        );
    }

    #[test]
    fn a_longer_match_supersedes_a_shorter_word_but_not_the_next_word() {
        assert_eq!(convert("干将、干将莫邪、大将"), "幹將、干將莫邪、大將");
        assert_eq!(
            convert("下面、下面条、皇后面前、皇后面条"),
            "下面、下麵條、皇后面前、皇后麵條"
        );
        assert_eq!(convert("发卡行发的发卡"), "發卡行發的髮卡");
    }

    #[test]
    fn context_selects_the_reading_without_translating_regional_terms() {
        for (source, expected) in [
            ("理发师发现了白发", "理髮師發現了白髮"),
            ("干净的树干、干涉和干杯", "乾淨的樹幹、干涉和乾杯"),
            ("皇后在王后后面吃面包", "皇后在王后後面吃麵包"),
            ("回复、恢复、重复、复制", "回覆、恢復、重複、複製"),
            ("历史、日历、台风、后台", "歷史、日曆、颱風、後臺"),
            ("一个系统的联系和关系", "一個系統的聯繫和關係"),
            ("鼠标、软件开发、数据库", "鼠標、軟件開發、數據庫"),
            ("签名、标签、签证、钟表", "簽名、標籤、簽證、鐘錶"),
        ] {
            assert_eq!(convert(source), expected);
        }
    }

    #[test]
    fn unmapped_text_and_each_utf16_boundary_survive_conversion() {
        for unchanged in [
            "",
            "hello@Graver.io",
            "https://graver.test/a?b=2&c=3#frag",
            "頭髮、發現、乾燥、幹活、皇后、後面、麵條、軟件",
            "éß\u{301}\r\n\0\u{e000}\u{20000}\u{1f680}",
        ] {
            assert_eq!(convert(unchanged), unchanged);
        }
        let input = "\u{1f680}头发 https://a.io/#Q 𰻝皇后\u{20000}（软件）";
        let output = convert(input);
        assert_eq!(
            output,
            "\u{1f680}頭髮 https://a.io/#Q 𰻞皇后\u{20000}（軟件）"
        );
        assert!(
            output
                .chars()
                .map(char::len_utf16)
                .eq(input.chars().map(char::len_utf16))
        );
    }

    #[test]
    fn every_rule_is_unique_executable_and_preserves_per_character_offsets() {
        let mut singles = HashSet::new();
        for pair in entries(CHARACTERS) {
            let mut chars = pair.chars();
            let (key, value) = (chars.next().unwrap(), chars.next().unwrap());
            assert_eq!(chars.next(), None, "{pair}");
            assert!(singles.insert(key), "{key}");
            assert_ne!(key, value);
            assert_eq!(key.len_utf16(), value.len_utf16(), "{pair}");
            assert_eq!(convert(&key.to_string()), value.to_string());
        }
        let mut words = HashSet::new();
        for pair in entries(PHRASES) {
            let (word, value) = pair.split_once('=').unwrap();
            assert!(word.chars().count() > 1 && words.insert(word), "{word}");
            assert!(
                word.chars()
                    .map(char::len_utf16)
                    .eq(value.chars().map(char::len_utf16)),
                "{pair}"
            );
            assert_eq!(convert(word), value, "{word}");
        }
        assert!(singles.len() >= 3_029);
        assert!(words.len() >= 450);
        eprintln!("{} characters, {} phrases", singles.len(), words.len());
    }
}
