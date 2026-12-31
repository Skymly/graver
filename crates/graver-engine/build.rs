//! Compile immutable, frequency-ordered posting lists. Neither Cargo nor the
//! running service needs Python, a download, or a mutable runtime cache.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=data/base.tsv");
    let base = std::fs::read_to_string("data/base.tsv").unwrap();
    let mut lists: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut character_counts = HashMap::new();
    let mut short_scores = HashMap::new();
    for row in base.lines() {
        let (_, rest) = row.split_once('\t').unwrap();
        let (text, count) = rest.split_once('\t').unwrap();
        if text.chars().count() == 1 {
            character_counts
                .entry(text.chars().next().unwrap())
                .or_insert(count.parse::<f64>().unwrap());
        }
    }
    let mut offset = 0u32;
    for row in base.split_inclusive('\n') {
        let (code, rest) = row.trim_end().split_once('\t').unwrap();
        let parts: Vec<_> = code.split('\'').collect();
        let full = parts.concat();
        let mut add = |key: String| {
            let list = lists.entry(key).or_default();
            if list.last() != Some(&offset) {
                list.push(offset);
            }
        };
        if parts.len() == 1 {
            for n in 1..code.len() {
                add(format!("~{}", &code[..n]));
            }
        } else {
            // Corpus counts favor news and place names. Back off to component
            // popularity for short codes with many competing expansions.
            let (text, count) = rest.split_once('\t').unwrap();
            let prior: f64 = text.chars().map(|c| character_counts[&c].ln()).sum();
            let score = count.parse::<f64>().unwrap().ln() + 0.48 * prior / parts.len() as f64;
            short_scores.insert(offset, score);
            let short: String = parts.iter().map(|p| p.as_bytes()[0] as char).collect();
            add(format!("+{short}"));
            if parts.len() == 2 {
                add(format!("+{}{}", parts[0], &parts[1][..1]));
                add(format!("+{}{}", &parts[0][..1], parts[1]));
            }
        }
        add(full);
        offset += row.len() as u32;
    }
    let mut index = Vec::new();
    let mut data = Vec::new();
    for (key, mut list) in lists {
        if key.starts_with('+') {
            list.sort_by(|a, b| short_scores[b].total_cmp(&short_scores[a]));
        }
        index.extend((data.len() as u32).to_le_bytes());
        data.extend(key.as_bytes());
        data.push(0);
        for id in list {
            data.extend(id.to_le_bytes());
        }
    }
    index.extend((data.len() as u32).to_le_bytes());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("index"), index).unwrap();
    std::fs::write(out.join("postings"), data).unwrap();
}
