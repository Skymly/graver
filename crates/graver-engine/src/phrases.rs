use crate::{Candidate, dictionary::Choice};
use std::collections::BTreeMap;
use std::fmt::Write;

/// User-defined exact codes, independent of both the system lexicon and IPC.
#[derive(Default, Debug)]
pub struct PhraseBook {
    entries: BTreeMap<String, BTreeMap<u8, String>>,
}

impl PhraseBook {
    pub const MAX_BYTES: usize = 128 * 1024;

    /// Returns the first invalid line, or zero for an oversized document.
    /// Exact duplicates are idempotent, conflicting ranks are never overwritten.
    pub fn parse(source: &str) -> Result<Self, usize> {
        if source.len() > Self::MAX_BYTES {
            return Err(0);
        }
        let mut book = Self::default();
        for (index, line) in source.trim_start_matches('\u{feff}').lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let number = index + 1;
            let (code, rest) = line.split_once('=').ok_or(number)?;
            let (rank, text) = rest.split_once(',').ok_or(number)?;
            let [position @ b'1'..=b'9'] = *rank.as_bytes() else {
                return Err(number);
            };
            if !(1..=64).contains(&code.len())
                || !code.bytes().all(|c| c.is_ascii_lowercase())
                || text.trim().is_empty()
                || text.chars().any(char::is_control)
                || text.encode_utf16().count() > 128
            {
                return Err(number);
            }
            let position = position - b'0';
            let values = book.entries.entry(code.into()).or_default();
            if values.iter().any(|(p, t)| (*p == position) != (t == text)) {
                return Err(number);
            }
            values.insert(position, text.into());
        }
        Ok(book)
    }

    pub fn source(&self) -> String {
        let mut out = String::new();
        for (code, entries) in &self.entries {
            for (rank, text) in entries {
                if !out.is_empty() {
                    out.push('\n');
                }
                write!(&mut out, "{code}={rank},{text}").unwrap();
            }
        }
        out
    }

    pub(super) fn apply(&self, code: &str, used: usize, choices: &mut Vec<Choice>) {
        let Some(entries) = self.entries.get(code) else {
            return;
        };
        choices.retain(|choice| !entries.values().any(|t| t == &choice.candidate.text));
        for (&rank, text) in entries {
            let index = usize::from(rank - 1).min(choices.len());
            choices.insert(
                index,
                Choice {
                    candidate: Candidate {
                        text: text.clone(),
                        comment: "自定义短语".into(),
                    },
                    used,
                    exact: false,
                },
            );
        }
    }
}
