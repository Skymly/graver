use crate::dictionary::{Choice, choices, single_characters};
use crate::{Frequencies, Input, KeyKind, PhraseBook, Update, punctuation};
use std::{cmp::Reverse, sync::Arc};

const MAX_CODE: usize = 128;

#[derive(Debug)]
pub(super) struct Pinyin {
    code: String,
    cursor: usize,
    segments: Vec<(String, String)>,
    choices: Vec<Choice>,
    active: usize,
    singles: bool,
    size: usize,
    correct_gn: bool,
    fuzzy_retroflex: bool,
    pub(super) punctuation: punctuation::State,
    pub(super) phrases: Arc<PhraseBook>,
    pub(super) counts: Option<Arc<Frequencies>>,
    pub(super) fixed_first: bool,
    pub(super) selected_word: Option<String>,
}

impl Default for Pinyin {
    fn default() -> Self {
        Self {
            code: String::new(),
            cursor: 0,
            segments: Vec::new(),
            choices: Vec::new(),
            active: 0,
            singles: false,
            size: 5,
            correct_gn: false,
            fuzzy_retroflex: false,
            punctuation: punctuation::State::default(),
            phrases: Arc::default(),
            counts: None,
            fixed_first: false,
            selected_word: None,
        }
    }
}

impl Pinyin {
    pub(super) fn configure(&mut self, size: usize, correct_gn: bool, fuzzy_retroflex: bool) {
        self.size = size.clamp(3, 9);
        self.correct_gn = correct_gn;
        self.fuzzy_retroflex = fuzzy_retroflex;
    }

    fn refresh(&mut self) {
        self.singles = false;
        self.choices = choices(&self.code, self.correct_gn, self.fuzzy_retroflex);
        if let Some(counts) = &self.counts
            && !counts.is_empty()
            && self.choices.len() > 1
        {
            let start = usize::from(self.fixed_first);
            self.choices[start..].sort_by_cached_key(|choice| {
                Reverse(if choice.exact {
                    counts
                        .get(&choice.candidate.text)
                        .copied()
                        .unwrap_or_default()
                } else {
                    0
                })
            });
        }
        self.phrases.apply(&self.code, &mut self.choices);
        self.active = 0;
    }

    fn insert(&mut self, ch: char) {
        let len = self.code.len() + self.segments.iter().map(|(s, _)| s.len()).sum::<usize>();
        if len < MAX_CODE {
            self.code.insert(self.cursor, ch);
            self.cursor += 1;
            self.refresh();
        }
    }

    fn reset(&mut self) {
        self.code.clear();
        self.segments.clear();
        self.cursor = 0;
        self.refresh();
    }

    fn is_idle(&self) -> bool {
        self.code.is_empty() && self.segments.is_empty()
    }

    fn confirmed(&self) -> String {
        self.segments
            .iter()
            .map(|(_, text)| text.as_str())
            .collect()
    }

    fn select(&mut self, index: usize) -> Option<String> {
        let item = self.choices.get(index)?;
        if self.counts.is_some() && item.exact && self.segments.is_empty() {
            self.selected_word = Some(item.candidate.text.clone());
        }
        self.confirm(item.used, item.candidate.text.clone())
    }

    fn confirm(&mut self, used: usize, text: String) -> Option<String> {
        let code = self.code.drain(..used).collect();
        self.segments.push((code, text));
        self.cursor = self.code.len();
        self.refresh();
        if self.code.is_empty() {
            let text = self.confirmed();
            self.reset();
            Some(text)
        } else {
            None
        }
    }

    pub(super) fn handle(&mut self, input: Input) -> Update {
        self.selected_word = None;
        let mut commit = None;
        let mut commit_cursor_back = 0;
        let mut consumed = false;
        match input {
            Input::Reset => {
                self.reset();
                self.punctuation.reset();
            }
            Input::Key(key) if key.modifiers.ctrl || key.modifiers.alt => {
                self.punctuation.after_digit = false;
            }
            Input::Key(key) if self.is_idle() => {
                if let Some((text, back)) = self.punctuation.idle(key.kind) {
                    commit = Some(text);
                    commit_cursor_back = back;
                    consumed = true;
                } else if let KeyKind::Char(ch @ 'a'..='z') = key.kind {
                    self.insert(ch);
                    consumed = true;
                }
            }
            Input::Key(key) => {
                consumed = true;
                let kind = match key.kind {
                    KeyKind::Char(';') => KeyKind::Down,
                    KeyKind::Char('-') => KeyKind::PageUp,
                    KeyKind::Char('=') => KeyKind::PageDown,
                    other => other,
                };
                match kind {
                    KeyKind::Char(ch)
                        if ch.is_ascii_lowercase() || (ch == '\'' && self.cursor > 0) =>
                    {
                        self.insert(ch);
                    }
                    // At the start of an existing code this cannot be a separator.
                    // Match the literal fallback TSF uses for an accepted key.
                    KeyKind::Char('\'') => {
                        commit = Some(format!("{}{}'", self.confirmed(), self.code));
                        self.reset();
                    }
                    KeyKind::Escape => self.reset(),
                    KeyKind::Char(ch @ ('[' | ']')) => {
                        if let Some(choice) = self.choices.get(self.active) {
                            let mut chars = choice.candidate.text.chars();
                            if let Some(selected) = if ch == '[' {
                                chars.next()
                            } else {
                                chars.next_back()
                            } {
                                commit = self.confirm(choice.used, selected.to_string());
                            }
                        } else {
                            commit = Some(format!("{}{}{ch}", self.confirmed(), self.code));
                            self.reset();
                        }
                    }
                    KeyKind::Char(ch) if ch.is_ascii_punctuation() || matches!(ch, '《' | '》') =>
                    {
                        // An implicit confirmation is not a learning event. A prefix
                        // choice leaves the rest of the code literal before the mark.
                        let mut text = self.confirmed();
                        let mut rest = self.code.as_str();
                        if let Some(choice) = self.choices.get(self.active) {
                            text.push_str(&choice.candidate.text);
                            rest = &rest[choice.used..];
                        }
                        text.push_str(rest);
                        let (mark, back) = self
                            .punctuation
                            .translate(ch)
                            .unwrap_or_else(|| (ch.into(), 0));
                        commit = Some(text + &mark);
                        commit_cursor_back = back;
                        self.reset();
                    }
                    KeyKind::Digit(0) if self.singles => self.refresh(),
                    KeyKind::Digit(0) => {
                        let choices = single_characters(&self.code);
                        if !choices.is_empty() {
                            self.singles = true;
                            self.choices = choices;
                            self.active = 0;
                        }
                    }
                    KeyKind::Backspace if !self.segments.is_empty() => {
                        let (code, _) = self.segments.pop().unwrap();
                        self.code.insert_str(0, &code);
                        self.cursor += code.len();
                        self.refresh();
                    }
                    KeyKind::Backspace if self.cursor > 0 => {
                        self.cursor -= 1;
                        self.code.remove(self.cursor);
                        self.refresh();
                    }
                    KeyKind::Delete if self.cursor < self.code.len() => {
                        self.code.remove(self.cursor);
                        self.refresh();
                    }
                    KeyKind::Left => self.cursor = self.cursor.saturating_sub(1),
                    KeyKind::Right => self.cursor = (self.cursor + 1).min(self.code.len()),
                    KeyKind::Up => self.active = self.active.saturating_sub(1),
                    KeyKind::Down => {
                        self.active = (self.active + 1).min(self.choices.len().saturating_sub(1))
                    }
                    KeyKind::PageUp if self.active >= self.size => {
                        self.active = (self.active / self.size - 1) * self.size
                    }
                    KeyKind::PageDown
                        if (self.active / self.size + 1) * self.size < self.choices.len() =>
                    {
                        self.active = (self.active / self.size + 1) * self.size;
                    }
                    KeyKind::PageUp | KeyKind::PageDown | KeyKind::Backspace | KeyKind::Delete => {}
                    KeyKind::Space if !self.choices.is_empty() => commit = self.select(self.active),
                    KeyKind::Space | KeyKind::Enter => {
                        commit = Some(self.confirmed() + &self.code);
                        self.reset();
                    }
                    KeyKind::Digit(n @ 1..=9) => {
                        if usize::from(n) <= self.size {
                            commit = self
                                .select(self.active / self.size * self.size + usize::from(n) - 1);
                        }
                    }
                    _ => consumed = false,
                }
            }
        }
        if self.is_idle() {
            self.counts = None;
        }
        let page = self.active / self.size;
        let prefix = self.confirmed();
        Update {
            consumed,
            commit,
            commit_cursor_back,
            cursor: prefix.encode_utf16().count() + self.cursor,
            preedit: prefix + &self.code,
            selected: self.active % self.size,
            page,
            pages: self.choices.len().div_ceil(self.size),
            candidates: self
                .choices
                .iter()
                .skip(page * self.size)
                .take(self.size)
                .map(|c| c.candidate.clone())
                .collect(),
        }
    }
}
