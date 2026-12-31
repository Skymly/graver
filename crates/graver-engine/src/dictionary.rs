use crate::Candidate;
use std::collections::HashSet;

const BASE: &str = include_str!("../data/base.tsv");
const INDEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/index"));
const POSTINGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/postings"));
const RECORDS: usize = INDEX.len() / 4 - 1;
const LIMIT: usize = 180;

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

fn offset(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize
}

// The index is generated together with BASE at build time, never read from
// the user dictionary. Each posting is an offset to a complete UTF-8 line.
fn record(index: usize) -> (&'static [u8], &'static [u8]) {
    let entry = &INDEX[index * 4..];
    let bytes = &POSTINGS[offset(entry)..offset(&entry[4..])];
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

fn sentence(input: &str) -> Option<String> {
    // Viterbi over character positions. A word's unigram likelihood also
    // penalizes gratuitous splits. Explicit apostrophes force a boundary.
    let end = input.len();
    let mut paths = vec![None; end + 1];
    paths[end] = Some((0.0, "", end));
    for start in (0..end).rev() {
        if input.as_bytes()[start] == b'\'' {
            continue;
        }
        let mut key = String::new();
        for (i, ch) in input[start..].bytes().take(40).enumerate() {
            if ch == b'\'' {
                continue;
            }
            key.push(ch as char);
            let stop = start + i + 1;
            let next = stop + usize::from(input.as_bytes().get(stop) == Some(&b'\''));
            let Some((tail, _, _)) = paths[next] else {
                continue;
            };
            if let Some(word) = lookup(&key).find(|w| boundaries_match(w.code, &input[start..stop]))
            {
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

pub(super) fn choices(input: &str, correct_gn: bool, fuzzy_retroflex: bool) -> Vec<Choice> {
    let mut choices = Vec::new();
    if input.is_empty() {
        return choices;
    }
    let mut seen = HashSet::new();
    let mut add = |text: &str, code: &str, used, exact| {
        if seen.insert(text.to_owned()) && choices.len() < LIMIT {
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
    let exact = words(ids).filter(|w| boundaries_match(w.code, input));
    let mut exact = exact.take(LIMIT);
    let winner = exact.next();
    if let Some(first) = &winner {
        add(first.text, first.code, input.len(), true);
    }
    // Keep the exact winner. Limit alternatives to a single changed initial
    // so fuzzy matching cannot grow exponentially with sentence length.
    if correct_gn && input.contains("gn") {
        let fixed = input.replace("gn", "ng");
        for word in lookup(&fixed.replace('\'', ""))
            .filter(|w| boundaries_match(w.code, &fixed))
            .take(3)
        {
            add(word.text, word.code, input.len(), false);
        }
    }
    if fuzzy_retroflex {
        for (i, _) in input.match_indices(['z', 'c', 's']).take(8) {
            let mut variant = input.to_owned();
            if input.as_bytes().get(i + 1) == Some(&b'h') {
                variant.remove(i + 1);
            } else {
                variant.insert(i + 1, 'h');
            }
            for word in lookup(&variant.replace('\'', ""))
                .filter(|w| boundaries_match(w.code, &variant))
                .take(2)
            {
                add(word.text, word.code, input.len(), false);
            }
        }
    }
    for word in exact {
        add(word.text, word.code, input.len(), true);
    }
    if let Some(text) = sentence(input) {
        add(&text, "", input.len(), false);
    }
    for word in lookup(&format!("+{key}")).take(40) {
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
    if winner.is_none() && input.len() >= 4 && !input.ends_with('\'') {
        for word in completions(input, &key, next) {
            add(word.text, word.code, input.len(), false);
        }
    }
    // The user can confirm just a leading word and continue converting.
    for end in (1..input.len().min(41)).rev() {
        if input.as_bytes()[end - 1] == b'\'' {
            continue;
        }
        let prefix = &input[..end];
        let used = end + usize::from(input.as_bytes()[end] == b'\'');
        for word in lookup(&prefix.replace('\'', ""))
            .filter(|w| boundaries_match(w.code, prefix))
            .take(12)
        {
            add(word.text, word.code, used, false);
        }
    }
    choices
}
