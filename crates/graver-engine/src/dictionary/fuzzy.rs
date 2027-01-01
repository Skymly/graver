use super::{Prefix, Word, words};
use std::collections::HashSet;

type Pair = (bool, &'static str, &'static str);

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FuzzyPairs {
    pub z_zh: bool,
    pub c_ch: bool,
    pub s_sh: bool,
    pub l_n: bool,
    pub f_h: bool,
    pub r_l: bool,
    pub an_ang: bool,
    pub en_eng: bool,
    pub in_ing: bool,
    pub ian_iang: bool,
    pub uan_uang: bool,
}

impl FuzzyPairs {
    pub fn retroflex(enabled: bool) -> Self {
        Self {
            z_zh: enabled,
            c_ch: enabled,
            s_sh: enabled,
            ..Self::default()
        }
    }

    fn initials(self) -> [Pair; 6] {
        [
            (self.z_zh, "z", "zh"),
            (self.c_ch, "c", "ch"),
            (self.s_sh, "s", "sh"),
            (self.l_n, "l", "n"),
            (self.f_h, "f", "h"),
            (self.r_l, "r", "l"),
        ]
    }

    fn finals(self) -> [Pair; 5] {
        [
            (self.an_ang, "an", "ang"),
            (self.en_eng, "en", "eng"),
            (self.in_ing, "in", "ing"),
            (self.ian_iang, "ian", "iang"),
            (self.uan_uang, "uan", "uang"),
        ]
    }

    // Only a dictionary reading tells us which letters are one sound. For
    // example, the an/ang rule must not turn xian into xiang or guan into guang.
    fn accepts(self, input: &str, reading: &str) -> bool {
        let (syllable, tail) = reading.split_once('\'').unwrap_or((reading, ""));
        let split = match syllable.as_bytes() {
            [b'z' | b'c' | b's', b'h', ..] => 2,
            b"n" | b"ng" | [b'a' | b'o' | b'e' | b'i' | b'u' | b'v', ..] => 0,
            _ => 1,
        };
        let (initial, rhyme) = syllable.split_at(split);
        variants(initial, self.initials()).any(|head| {
            let Some(rest) = input.strip_prefix(head) else {
                return false;
            };
            variants(rhyme, self.finals()).any(|ending| {
                let Some(rest) = rest.strip_prefix(ending) else {
                    return false;
                };
                let rest = rest.strip_prefix('\'').unwrap_or(rest);
                if tail.is_empty() {
                    rest.is_empty()
                } else {
                    self.accepts(rest, tail)
                }
            })
        })
    }

    pub(super) fn matches(self, input: &str) -> Vec<Word> {
        if self == Self::default() {
            return Vec::new();
        }
        // The index stores joined keys. Explore only existing prefixes and
        // merge paths that reached the same key at the same input position.
        let mut pending = vec![(Prefix::ROOT, input, false)];
        let mut visited = HashSet::new();
        let mut matches = Vec::new();
        while let Some((prefix, remaining, changed)) = pending.pop() {
            if !visited.insert((prefix, remaining.len(), changed)) {
                continue;
            }
            let Some(&ch) = remaining.as_bytes().first() else {
                if changed && let Some(ids) = prefix.postings() {
                    matches.extend(
                        words(ids)
                            .filter(|word| self.accepts(input, word.code))
                            .take(12),
                    );
                }
                continue;
            };
            if ch == b'\'' {
                pending.push((prefix, &remaining[1..], changed));
                continue;
            }
            if let Some(next) = prefix.push(ch) {
                pending.push((next, &remaining[1..], changed));
            }
            for (enabled, a, b) in self.initials().into_iter().chain(self.finals()) {
                if enabled {
                    for (from, to) in [(a, b), (b, a)] {
                        if let Some(rest) = remaining.strip_prefix(from)
                            && let Some(next) = to.bytes().try_fold(prefix, Prefix::push)
                        {
                            pending.push((next, rest, true));
                        }
                    }
                }
            }
        }
        matches.sort_by(|a, b| b.frequency.total_cmp(&a.frequency));
        matches.truncate(24);
        matches
    }
}

fn variants<const N: usize>(sound: &str, pairs: [Pair; N]) -> impl Iterator<Item = &str> {
    std::iter::once(sound).chain(pairs.into_iter().filter_map(move |(enabled, a, b)| {
        if enabled && sound == a {
            Some(b)
        } else if enabled && sound == b {
            Some(a)
        } else {
            None
        }
    }))
}

#[cfg(test)]
pub(super) const ALL: FuzzyPairs = FuzzyPairs {
    z_zh: true,
    c_ch: true,
    s_sh: true,
    l_n: true,
    f_h: true,
    r_l: true,
    an_ang: true,
    en_eng: true,
    in_ing: true,
    ian_iang: true,
    uan_uang: true,
};

#[cfg(test)]
mod tests {
    use super::{super::choices, ALL, FuzzyPairs};

    #[test]
    fn each_pair_works_in_both_directions_after_exact_readings() {
        let off = FuzzyPairs::default();
        for (pairs, forward, reverse) in [
            (
                FuzzyPairs { z_zh: true, ..off },
                ("zongguo", "中国"),
                ("zhiji", "自己"),
            ),
            (
                FuzzyPairs { c_ch: true, ..off },
                ("cenggong", "成功"),
                ("chankao", "参考"),
            ),
            (
                FuzzyPairs { s_sh: true, ..off },
                ("surufa", "输入法"),
                ("shige", "四个"),
            ),
            (
                FuzzyPairs { l_n: true, ..off },
                ("niangge", "两个"),
                ("lihao", "你好"),
            ),
            (
                FuzzyPairs { f_h: true, ..off },
                ("hazhan", "发展"),
                ("fangzhou", "杭州"),
            ),
            (
                FuzzyPairs { r_l: true, ..off },
                ("liben", "日本"),
                ("rongyi", "龙椅"),
            ),
            (
                FuzzyPairs {
                    an_ang: true,
                    ..off
                },
                ("fanfa", "方法"),
                ("fangfa", "犯法"),
            ),
            (
                FuzzyPairs {
                    en_eng: true,
                    ..off
                },
                ("penyou", "朋友"),
                ("pengyou", "喷油"),
            ),
            (
                FuzzyPairs {
                    in_ing: true,
                    ..off
                },
                ("minbai", "明白"),
                ("mingbai", "民百"),
            ),
            (
                FuzzyPairs {
                    ian_iang: true,
                    ..off
                },
                ("xiangzai", "现在"),
                ("xianguan", "相关"),
            ),
            (
                FuzzyPairs {
                    uan_uang: true,
                    ..off
                },
                ("guanzhou", "广州"),
                ("guangli", "管理"),
            ),
        ] {
            for (code, text) in [forward, reverse] {
                let original = choices(code, false, off);
                assert!(!original.iter().any(|c| c.candidate.text == text), "{code}");
                for enabled in [pairs, ALL] {
                    let result = choices(code, false, enabled);
                    let rank = result
                        .iter()
                        .position(|c| c.candidate.text == text)
                        .unwrap_or_else(|| panic!("{code} -> {text}"));
                    if code == forward.0 {
                        assert!(rank < 9, "{code}");
                    }
                    assert_eq!(result[rank].used, code.len());
                    assert!(!result[rank..].iter().any(|c| c.exact));
                    assert!(
                        original
                            .iter()
                            .take_while(|c| c.exact)
                            .map(|c| &c.candidate)
                            .eq(result.iter().take_while(|c| c.exact).map(|c| &c.candidate))
                    );
                }
            }
        }
    }

    #[test]
    fn multiple_syllables_can_each_change_both_initial_and_final() {
        for (code, text, reading) in [
            ("sansen", "上升", "shang'sheng"),
            ("san'sen", "上升", "shang'sheng"),
            ("can'zen", "长征", "chang'zheng"),
            ("lin'bo", "宁波", "ning'bo"),
            (
                "zong'fualen'minggongfeguo",
                "中华人民共和国",
                "zhong'hua'ren'min'gong'he'guo",
            ),
        ] {
            let result = choices(code, false, ALL);
            let item = result
                .iter()
                .find(|item| item.candidate.text == text)
                .unwrap_or_else(|| panic!("{code} -> {text}"));
            assert_eq!(item.candidate.comment, reading);
            assert_eq!(item.used, code.len());
            assert!(!item.exact);
        }
    }

    #[test]
    fn pairs_do_not_match_substrings_cross_boundaries_or_chain_initials() {
        let an = FuzzyPairs {
            an_ang: true,
            ..FuzzyPairs::default()
        };
        for (pairs, code, forbidden) in [
            (an, "guanzhou", "广州"),
            (an, "xiangzai", "现在"),
            (ALL, "milgbai", "明白"),
            (ALL, "zfongguo", "中国"),
            (ALL, "niben", "日本"),
            (ALL, "zo'ngguo", "中国"),
            (ALL, "san's'en", "上升"),
            (ALL, "li'nbo", "宁波"),
            (ALL, "l", "嗯"),
        ] {
            assert!(
                !choices(code, false, pairs)
                    .iter()
                    .any(|c| c.candidate.text == forbidden),
                "{code} -> {forbidden}"
            );
        }
    }
}
