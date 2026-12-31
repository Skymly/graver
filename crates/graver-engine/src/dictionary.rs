use crate::Candidate;
use std::collections::HashSet;

mod fuzzy;
pub use fuzzy::FuzzyPairs;

const BASE: &str = include_str!("../data/base.tsv");
const INDEX: &[[u8; 4]] = include_bytes!(concat!(env!("OUT_DIR"), "/index"))
    .as_chunks::<4>()
    .0;
const POSTINGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/postings"));
const RECORDS: usize = INDEX.len() - 1;
const LIMIT: usize = 180;
const ABBREVIATION_LIMIT: usize = 40;

#[derive(Debug)]
pub(super) struct Choice {
    pub candidate: Candidate,
    pub used: usize,
    pub exact: bool,
}

struct Word {
    code: &'static str,
    text: &'static str,
    frequency: f64,
}

fn offset(bytes: &[u8; 4]) -> usize {
    u32::from_le_bytes(*bytes) as usize
}

// The index is generated together with BASE at build time, never read from
// the user dictionary. Each posting is an offset to a complete UTF-8 line.
fn record(index: usize) -> (&'static [u8], &'static [u8]) {
    let bytes = &POSTINGS[offset(&INDEX[index])..offset(&INDEX[index + 1])];
    let len = bytes.iter().position(|b| *b == 0).unwrap();
    (&bytes[..len], &bytes[len + 1..])
}

// Exact postings and the first strictly greater key share a binary search.
fn search(key: &str) -> (&'static [u8], usize) {
    let (mut lo, mut hi) = (0, RECORDS);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let (code, ids) = record(mid);
        match code.cmp(key.as_bytes()) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return (ids, mid + 1),
        }
    }
    (&[], lo)
}

fn lookup(key: &str) -> impl Iterator<Item = Word> {
    words(search(key).0)
}

// Traverse the sorted keys as a trie. The current range shares `depth`
// letters, so its next bytes are sorted, with NUL for an exact key first.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Prefix {
    lo: usize,
    hi: usize,
    depth: usize,
}

impl Prefix {
    const ROOT: Self = Self {
        lo: 0,
        hi: RECORDS,
        depth: 0,
    };

    fn push(self, ch: u8) -> Option<Self> {
        if !ch.is_ascii_lowercase() {
            return None;
        }
        let next = |entry: &[u8; 4]| POSTINGS[offset(entry) + self.depth];
        let lo = self.lo + INDEX[self.lo..self.hi].partition_point(|entry| next(entry) < ch);
        if lo == self.hi || next(&INDEX[lo]) != ch {
            return None;
        }
        let hi = lo + INDEX[lo..self.hi].partition_point(|entry| next(entry) <= ch);
        Some(Self {
            lo,
            hi,
            depth: self.depth + 1,
        })
    }

    fn postings(self) -> Option<&'static [u8]> {
        let end = offset(&INDEX[self.lo]) + self.depth;
        (POSTINGS[end] == 0).then(|| &POSTINGS[end + 1..offset(&INDEX[self.lo + 1])])
    }
}

// Yield ends in the original code, not in the separator-free lookup key.
fn prefixes(input: &str) -> impl Iterator<Item = (usize, &'static [u8])> {
    let mut prefix = Prefix::ROOT;
    let mut bytes = input.bytes().enumerate();
    std::iter::from_fn(move || {
        for (i, ch) in bytes.by_ref() {
            if ch == b'\'' {
                continue;
            }
            prefix = prefix.push(ch)?;
            if let Some(ids) = prefix.postings() {
                return Some((i + 1, ids));
            }
        }
        None
    })
}

fn words(ids: &'static [u8]) -> impl Iterator<Item = Word> {
    ids.as_chunks::<4>().0.iter().map(|id| {
        let row = BASE[offset(id)..].split_once('\n').unwrap().0;
        let (code, rest) = row.split_once('\t').unwrap();
        let (text, count) = rest.split_once('\t').unwrap();
        Word {
            code,
            text,
            frequency: count.parse().unwrap(),
        }
    })
}

fn boundaries_match(code: &str, input: &str) -> bool {
    if !input.contains('\'') {
        return true;
    }
    let mut boundaries = code.split('\'').scan(0, |offset, part| {
        *offset += part.len();
        Some(*offset)
    });
    // Only typed separators constrain the reading. The last syllable of
    // a prefix can still be incomplete, e.g. "ni'ha" matches "ni'hao".
    for (index, (pos, _)) in input.match_indices('\'').enumerate() {
        let at = pos - index;
        if !boundaries.any(|n| n == at) {
            return false;
        }
    }
    true
}

fn completions(input: &str, key: &str, start: usize) -> Vec<Word> {
    // Full codes sharing this prefix are adjacent. Bound both fan-out and
    // homophones rather than materializing all prefixes in the dictionary.
    let mut best = Vec::with_capacity(4);
    for index in start..RECORDS.min(start + 96) {
        let (code, ids) = record(index);
        if !code.starts_with(key.as_bytes()) {
            break;
        }
        for word in words(ids).take(3) {
            if word.code.find('\'').is_none_or(|n| n >= key.len())
                || !boundaries_match(word.code, input)
            {
                continue;
            }
            let rank = best.partition_point(|w: &Word| w.frequency >= word.frequency);
            if rank < 3 {
                best.insert(rank, word);
                best.truncate(3);
            }
        }
    }
    best
}

fn sentence(input: &str, syllables: bool) -> Option<String> {
    // Viterbi over character positions. A word's unigram likelihood also
    // penalizes gratuitous splits. Explicit apostrophes force a boundary.
    let end = input.len();
    let mut paths = vec![None; end + 1];
    paths[end] = Some((0.0, "", end));
    for start in (0..end).rev() {
        if input.as_bytes()[start] == b'\''
            || (syllables && start != 0 && input.as_bytes()[start - 1] != b'\'')
        {
            continue;
        }
        for (len, ids) in prefixes(&input[start..]) {
            let stop = start + len;
            let next = stop + usize::from(input.as_bytes().get(stop) == Some(&b'\''));
            let Some((tail, _, _)) = paths[next] else {
                continue;
            };
            if let Some(word) = words(ids).find(|w| {
                if syllables {
                    w.code == &input[start..stop]
                } else {
                    boundaries_match(w.code, &input[start..stop])
                }
            }) {
                let score = tail + word.frequency.ln() - 18.0;
                if paths[start].is_none_or(|(best, _, _)| best < score) {
                    paths[start] = Some((score, word.text, next));
                }
            }
        }
    }
    let mut result = String::new();
    let mut at = 0;
    while at < end {
        let (_, text, next) = paths[at]?;
        result.push_str(text);
        at = next;
    }
    Some(result)
}

/// Convert just the leading syllable, falling back to an initial for codes
/// like "yy". Never consume letters after an explicit syllable boundary.
pub(super) fn single_characters(input: &str) -> Vec<Choice> {
    let head = input.split('\'').next().unwrap_or_default();
    for end in (1..=head.len().min(8)).rev() {
        let used = end + usize::from(input.as_bytes().get(end) == Some(&b'\''));
        let mut seen = HashSet::new();
        let mut singles = Vec::new();
        for word in lookup(&head[..end])
            .chain(lookup(&format!("~{}", &head[..end])))
            .filter(|word| word.text.chars().count() == 1 && seen.insert(word.text))
            .take(LIMIT)
        {
            singles.push(Choice {
                candidate: Candidate {
                    text: word.text.into(),
                    comment: word.code.into(),
                },
                used,
                exact: used == input.len() && word.code == &head[..end],
            });
        }
        if !singles.is_empty() {
            return singles;
        }
    }
    Vec::new()
}

pub(super) fn choices(input: &str, correct_gn: bool, fuzzy: FuzzyPairs) -> Vec<Choice> {
    collect(input, correct_gn, fuzzy, false)
}

pub(super) fn syllable_choices(input: &str, fuzzy: FuzzyPairs) -> Vec<Choice> {
    collect(input, false, fuzzy, true)
}

// A single double-pinyin key can represent several possible syllables.
// Rank their completions together rather than favoring the first key.
pub(super) fn syllable_prefix(input: &str, endings: &[&str], used: usize) -> Vec<Choice> {
    let mut best = Vec::new();
    for ending in endings {
        let code = if input.is_empty() {
            ending.to_string()
        } else {
            format!("{input}'{ending}")
        };
        best.extend(
            lookup(&code.replace('\'', ""))
                .filter(|w| w.code == code)
                .take(9),
        );
    }
    best.sort_by(|a, b| b.frequency.total_cmp(&a.frequency));
    let mut seen = HashSet::new();
    best.into_iter()
        .filter(|w| seen.insert(w.text))
        .take(12)
        .map(|w| Choice {
            candidate: Candidate {
                text: w.text.into(),
                comment: w.code.into(),
            },
            used,
            exact: false,
        })
        .collect()
}

fn collect(input: &str, correct_gn: bool, fuzzy: FuzzyPairs, syllables: bool) -> Vec<Choice> {
    let mut choices = Vec::new();
    if input.is_empty() {
        return choices;
    }
    let composed = sentence(input, syllables);
    // Readings such as "si" fill the base budget with exact words. Reserve
    // space for the bounded fuzzy list without demoting any exact candidate.
    let alternatives = fuzzy.matches(input);
    let capacity = LIMIT + alternatives.len();
    let mut seen = HashSet::<&str>::new();
    let mut add = |text, code: &str, used, exact| {
        if choices.len() < capacity && seen.insert(text) {
            choices.push(Choice {
                candidate: Candidate {
                    text: text.into(),
                    comment: code.into(),
                },
                used,
                exact,
            });
        }
    };
    let key = input.replace('\'', "");
    let (ids, next) = search(&key);
    let matches = |code: &str, input: &str| {
        if syllables {
            code == input
        } else {
            boundaries_match(code, input)
        }
    };
    let exact = words(ids).filter(|w| matches(w.code, input));
    let mut exact = exact.take(LIMIT).peekable();
    let has_exact = exact.peek().is_some();
    for word in exact {
        add(word.text, word.code, input.len(), true);
    }
    // Only the exact readings above may be learned, even if a fuzzy word
    // is more frequent than every exact match.
    if correct_gn && input.contains("gn") {
        let fixed = input.replace("gn", "ng");
        for word in lookup(&fixed.replace('\'', ""))
            .filter(|w| boundaries_match(w.code, &fixed))
            .take(3)
        {
            add(word.text, word.code, input.len(), false);
        }
    }
    for word in alternatives {
        add(word.text, word.code, input.len(), false);
    }
    if let Some(text) = composed.as_deref() {
        add(text, "", input.len(), false);
    }
    if !syllables {
        for word in lookup(&format!("+{key}")).take(ABBREVIATION_LIMIT) {
            // A typed separator can still precede the next initial ("xi'a").
            // It must denote an actual boundary in the expanded reading.
            if !input.contains('\'')
                || (boundaries_match(word.code, input)
                    && word
                        .code
                        .bytes()
                        .filter(|&ch| ch != b'\'')
                        .take(key.len())
                        .eq(key.bytes()))
            {
                add(word.text, word.code, input.len(), false);
            }
        }
        if !input.contains('\'') {
            for word in lookup(&format!("~{key}")).take(30) {
                add(word.text, word.code, input.len(), false);
            }
        }
        if !has_exact && input.len() >= 4 && !input.ends_with('\'') {
            for word in completions(input, &key, next) {
                add(word.text, word.code, input.len(), false);
            }
        }
    }
    // The user can confirm just a leading word and continue converting.
    let parts: Vec<_> = prefixes(input)
        .take_while(|(end, _)| *end < input.len())
        .filter(|(end, _)| !syllables || input.as_bytes()[*end] == b'\'')
        .collect();
    for (end, ids) in parts.into_iter().rev() {
        let prefix = &input[..end];
        let used = end + usize::from(input.as_bytes()[end] == b'\'');
        for word in words(ids).filter(|w| matches(w.code, prefix)).take(12) {
            add(word.text, word.code, used, false);
        }
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };

    // This reading exceeds 40 letters even without the manual separators.
    const READING: &str = "xiang'gang'shang'hai'hui'feng'yin'xing'you'xian'gong'si";
    const WORD: &str = "香港上海汇丰银行有限公司";

    #[test]
    fn long_words_are_usable_as_segments_and_inside_a_sentence() {
        for (code, separator) in [(READING.replace('\'', ""), ""), (READING.to_owned(), "'")] {
            let exact = choices(&code, false, FuzzyPairs::default());
            assert!(exact[0].exact);
            assert_eq!(exact[0].candidate.text, WORD);

            let input = format!("{code}{separator}nihao");
            let result = choices(&input, false, FuzzyPairs::default());
            assert_eq!(result[0].candidate.text, format!("{WORD}你好"));
            assert_eq!(result[0].used, input.len());
            assert!(!result[0].exact);
            let part = result
                .iter()
                .find(|item| item.candidate.text == WORD)
                .unwrap();
            assert_eq!(&input[part.used..], "nihao");
            assert_eq!(part.candidate.comment, READING);
            assert!(!part.exact);

            let inside = choices(&format!("nihao{code}nihao"), false, FuzzyPairs::default());
            assert_eq!(inside[0].candidate.text, format!("你好{WORD}你好"));
        }
    }

    #[test]
    fn completions_and_segment_choices_respect_manual_boundaries() {
        let prefix = READING.strip_suffix('i').unwrap();
        let result = choices(prefix, false, FuzzyPairs::default());
        assert!(
            result.iter().any(|item| item.candidate.text == WORD
                && item.used == prefix.len()
                && !item.exact)
        );
        let split = prefix.replacen("xiang", "xi'ang", 1);
        assert!(
            !choices(&split, false, FuzzyPairs::default())
                .iter()
                .any(|item| item.candidate.text == WORD)
        );
        let result = choices("xi'an'ni", false, FuzzyPairs::default());
        assert_eq!(result[0].candidate.text, "西安你");
        assert!(!result.iter().any(|item| item.candidate.text == "先"));
        let city = result
            .iter()
            .position(|item| item.candidate.text == "西安")
            .unwrap();
        let first_syllable = result.iter().position(|item| item.used == 3).unwrap();
        assert!(city < first_syllable);
        assert_eq!(result[city].used, 6);
        assert_eq!(single_characters("xi'an'ni")[0].used, 3);
    }

    #[test]
    fn long_sentence_refresh_returns_the_whole_reading_within_budget() {
        let off = FuzzyPairs::default();
        for (code, text, repeats, pairs) in [
            ("jintiantianqihenhaonihao", "今天天气很好你好", 5, off),
            ("ni'hao", "你好", 20, off),
            ("zhongguo", "中国", 64, off),
            ("a", "啊", 512, off),
            ("shangsheng", "上升", 12, fuzzy::ALL),
            ("zhongguo", "中国", 64, fuzzy::ALL),
        ] {
            let input = code.repeat(repeats);
            let expected = text.repeat(repeats);
            let refresh = || {
                let start = Instant::now();
                let result = black_box(choices(black_box(&input), false, pairs));
                let elapsed = start.elapsed();
                assert_eq!(result[0].candidate.text, expected);
                assert_eq!(result[0].used, input.len());
                assert!(!result[0].exact);
                elapsed
            };
            refresh();
            if cfg!(debug_assertions) {
                continue;
            }

            // Warm single-key refreshes. A scheduling pause should not fail a run.
            let mut p95 = [Duration::ZERO; 5];
            for round in &mut p95 {
                let mut samples: [_; 31] = std::array::from_fn(|_| refresh());
                samples.sort_unstable();
                *round = samples[samples.len() * 95 / 100];
            }
            p95.sort_unstable();
            eprintln!(
                "{code} x {repeats}, fuzzy={}: choices P95 (5 x 31) = {p95:?}",
                pairs != off
            );
            assert!(
                p95[2] < Duration::from_millis(3),
                "{code} x {repeats}: {p95:?}"
            );
        }
    }
}
