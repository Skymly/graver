use crate::ShuangpinScheme;
use crate::dictionary::{
    Choice, FuzzyPairs, choices, single_characters, syllable_choices, syllable_prefix,
};
use crate::{
    Candidate, Frequencies, Input, KeyEvent, KeyKind, MAX_PREEDIT_UTF16, PhraseBook, Update,
    punctuation,
};
use std::{cmp::Reverse, sync::Arc};

// Leave room for a closing pair or a two-unit punctuation mark.
const MAX_CODE: usize = MAX_PREEDIT_UTF16 - 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyBindings {
    pub page_pgup_pgdn: bool,
    pub page_minus_equal: bool,
    pub page_comma_period: bool,
    pub page_brackets: bool,
    pub page_tab: bool,
    pub bracket_select: bool,
    pub second_third_semicolon_quote: bool,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            page_pgup_pgdn: true,
            page_minus_equal: true,
            page_comma_period: false,
            page_brackets: false,
            page_tab: false,
            bracket_select: true,
            second_third_semicolon_quote: false,
        }
    }
}

impl KeyBindings {
    fn resolve(self, key: KeyEvent) -> KeyKind {
        use KeyKind::*;
        match key.kind {
            Char(';') if self.second_third_semicolon_quote => Digit(2),
            Char('\'') if self.second_third_semicolon_quote => Digit(3),
            Char(';') => Down,
            PageUp | PageDown if !self.page_pgup_pgdn || key.modifiers.shift => Other,
            PanelPageUp => PageUp,
            PanelPageDown => PageDown,
            Char('-') if self.page_minus_equal => PageUp,
            Char('=') if self.page_minus_equal => PageDown,
            Char(',') if self.page_comma_period => PageUp,
            Char('.') if self.page_comma_period => PageDown,
            Char('[') if self.page_brackets => PageUp,
            Char(']') if self.page_brackets => PageDown,
            Tab if self.page_tab && key.modifiers.shift => PageUp,
            Tab if self.page_tab => PageDown,
            other => other,
        }
    }
}

// The editable code is ASCII. Derive the mode after each edit so deleting a
// trigger (even in the middle) never leaves stale literal or mixed state.
fn address(code: &str) -> bool {
    code.bytes()
        .any(|ch| !ch.is_ascii_alphabetic() && !matches!(ch, b'\'' | b';'))
}

fn address_char(code: &str, cursor: usize, kind: KeyKind) -> Option<char> {
    let ch = match kind {
        KeyKind::Char(ch) => ch,
        KeyKind::Digit(n @ 0..=9) => char::from(b'0' + n),
        _ => return None,
    };
    let head = &code[..cursor];
    let begins = match ch {
        '@' => true,
        ':' => ["http", "https", "ftp"]
            .iter()
            .any(|s| head.eq_ignore_ascii_case(s)),
        '.' => ["www", "mail", "news", "bbs", "blog"]
            .iter()
            .any(|s| head.eq_ignore_ascii_case(s)),
        _ => false,
    };
    (begins
        || ((ch.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(ch))
            && address(code)))
    .then_some(ch)
}

// Boundaries are byte offsets in the expanded reading and the user's raw
// keys. Never replace the editable buffer with an expanded spelling.
#[derive(Default)]
struct Reading {
    text: String,
    ends: Vec<(usize, usize)>,
}

impl Reading {
    fn decode(scheme: &ShuangpinScheme, code: &str) -> Self {
        // Interjections without a vowel have no portable two-key layout.
        // A trailing separator explicitly chooses the bare pronunciation.
        if let Some(raw @ ("m" | "n" | "ng" | "hm" | "hng")) = code.strip_suffix('\'') {
            return Self {
                text: raw.to_owned(),
                ends: vec![(raw.len(), code.len())],
            };
        }
        let mut result = Self::default();
        let mut offset = 0;
        while let Some(pair) = code.get(offset..offset + 2) {
            let Some(syllable) = scheme.decode(pair) else {
                break;
            };
            if offset != 0 {
                result.text.push('\'');
            }
            result.text.push_str(syllable);
            offset += 2;
            offset += usize::from(code.as_bytes().get(offset) == Some(&b'\''));
            result.ends.push((result.text.len(), offset));
        }
        result
    }

    fn used(&self) -> usize {
        self.ends.last().map_or(0, |&(_, raw)| raw)
    }

    fn choices(
        &self,
        scheme: &ShuangpinScheme,
        code: &str,
        fuzzy: FuzzyPairs,
        singles: bool,
    ) -> Vec<Choice> {
        let mut result = if singles {
            single_characters(&self.text)
        } else {
            syllable_choices(&self.text, fuzzy)
        };
        result.retain_mut(|item| {
            let end = item.used - usize::from(self.text[..item.used].ends_with('\''));
            let Ok(index) = self.ends.binary_search_by_key(&end, |&(pos, _)| pos) else {
                return false;
            };
            item.used = self.ends[index].1;
            item.exact &= item.used == code.len();
            true
        });
        if (singles && !self.ends.is_empty()) || code.is_empty() || code.ends_with('\'') {
            return result;
        }
        if code.len() == self.used() + 1 {
            let first = code.as_bytes()[self.used()] as char;
            let mut completions = syllable_prefix(&self.text, &scheme.prefixes(first), code.len());
            completions.extend(result);
            return completions;
        }
        let Some(last) = code.len().checked_sub(2) else {
            return result;
        };
        let (head, pair) = code.split_at(last);
        let leading = if head.is_empty() {
            ""
        } else if let Some(&(end, _)) = self.ends.iter().find(|&&(_, pos)| pos == last) {
            &self.text[..end]
        } else {
            return result;
        };
        // Keep standard single syllables (notably hk = huai). Supplement
        // word-final readings only when the alternative forms a real word.
        let alias = if scheme.id == "xiaohe" && !leading.is_empty() {
            match pair.as_bytes()[1] {
                b'k' => scheme
                    .decode(&format!("{}c", &pair[..1]))
                    .filter(|s| s.ends_with("ao")),
                b'b' => scheme
                    .decode(&format!("{}o", &pair[..1]))
                    .filter(|s| s.ends_with("uo")),
                _ => None,
            }
        } else {
            None
        };
        let alternate = scheme.alternate(pair);
        if let Some(other) = alternate.or(alias) {
            let insert = result.partition_point(|item| item.exact);
            let mut alternatives = syllable_prefix(leading, &[other], code.len());
            alternatives.retain(|alt| {
                if let Some(existing) = result
                    .iter_mut()
                    .find(|item| item.candidate.text == alt.candidate.text)
                {
                    if alternate.is_some() {
                        existing.candidate.comment.push('/');
                        existing.candidate.comment.push_str(&alt.candidate.comment);
                    }
                    return false;
                }
                true
            });
            result.splice(insert..insert, alternatives);
        }
        result
    }
}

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
    pub(super) fuzzy: FuzzyPairs,
    pub(super) keys: KeyBindings,
    pub(super) scheme: Option<Arc<ShuangpinScheme>>,
    pub(super) punctuation: punctuation::State,
    pub(super) phrases: Arc<PhraseBook>,
    pub(super) counts: Option<Arc<Frequencies>>,
    pub(super) fixed_first: bool,
    pub(super) selected_word: Option<String>,
    pub(super) traditional: bool,
    pub(super) pins: Arc<crate::PinnedWords>,
    pub(super) dictionaries: Arc<crate::DictionaryWords>,
    pub(super) number_select: bool,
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
            fuzzy: FuzzyPairs::default(),
            keys: KeyBindings::default(),
            scheme: None,
            punctuation: punctuation::State::default(),
            phrases: Arc::default(),
            counts: None,
            fixed_first: false,
            selected_word: None,
            traditional: false,
            pins: Arc::default(),
            dictionaries: Arc::default(),
            number_select: false,
        }
    }
}

impl Pinyin {
    pub(super) fn configure(&mut self, size: usize, correct_gn: bool, fuzzy_retroflex: bool) {
        self.size = size.clamp(3, 9);
        self.correct_gn = correct_gn;
        self.fuzzy = FuzzyPairs::retroflex(fuzzy_retroflex);
    }

    pub(super) fn v_mode(&self) -> bool {
        self.scheme.is_none()
            && self.segments.is_empty()
            && self.code.starts_with('v')
            && self.code[1..]
                .bytes()
                .all(|ch| ch.is_ascii_digit() || b".:-+*/()".contains(&ch))
    }

    fn refresh(&mut self) {
        self.singles = false;
        self.number_select = false;
        self.active = 0;
        if self.v_mode() {
            self.choices = crate::v_mode::candidates(&self.code[1..])
                .into_iter()
                .map(|text| Choice {
                    candidate: Candidate {
                        text,
                        comment: String::new(),
                    },
                    used: self.code.len(),
                    exact: false,
                })
                .collect();
            return;
        }
        if self.code.is_empty() || address(&self.code) {
            self.choices.clear();
            return;
        }
        let split = self
            .code
            .find(|c: char| c.is_ascii_uppercase())
            .unwrap_or(self.code.len());
        let (pinyin, suffix) = self.code.split_at(split);
        let reading = self.scheme.as_ref().map(|s| Reading::decode(s, pinyin));
        self.choices = if let (Some(scheme), Some(reading)) = (&self.scheme, &reading) {
            reading.choices(scheme, pinyin, self.fuzzy, false)
        } else {
            choices(pinyin, self.correct_gn, self.fuzzy)
        };
        // Rebuild the overlay on every immutable snapshot. Importing a word
        // does not add it to the built-in dictionary or the learning store.
        let decoded = reading
            .as_ref()
            .filter(|r| r.used() == pinyin.len())
            .map(|r| r.text.replace('\'', ""));
        if !self.dictionaries.is_empty() {
            let lookup = decoded.as_deref().unwrap_or(pinyin);
            if (self.scheme.is_none() || decoded.is_some())
                && let Some(words) = self.dictionaries.get(lookup)
            {
                let present: std::collections::HashSet<_> =
                    words.iter().map(String::as_str).collect();
                self.choices
                    .retain(|item| !present.contains(item.candidate.text.as_str()));
                self.choices.splice(
                    0..0,
                    words.iter().map(|word| Choice {
                        candidate: Candidate {
                            text: word.clone(),
                            comment: "分类词库".into(),
                        },
                        used: pinyin.len(),
                        exact: false,
                    }),
                );
            }
        }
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
        // Counts preserve the fixed first word. Stable promotion moves only
        // existing exact words; explicit phrase positions are inserted last.
        if let Some(words) = self.pins.get(pinyin) {
            let ranks: std::collections::HashMap<_, _> = words
                .iter()
                .enumerate()
                .map(|(n, w)| (w.as_str(), n))
                .collect();
            self.choices.sort_by_cached_key(|choice| {
                if choice.exact {
                    ranks
                        .get(choice.candidate.text.as_str())
                        .copied()
                        .unwrap_or(usize::MAX)
                } else {
                    usize::MAX
                }
            });
        }
        if let Some(expanded) = decoded {
            self.phrases
                .apply(&expanded, pinyin.len(), &mut self.choices);
        }
        self.phrases.apply(pinyin, pinyin.len(), &mut self.choices);
        if !suffix.is_empty() {
            self.choices.retain_mut(|item| {
                if item.used != split {
                    return false;
                }
                item.used = self.code.len();
                item.exact = false;
                item.candidate.text.push_str(suffix);
                item.candidate.text != self.code
            });
            self.choices.insert(
                1.min(self.choices.len()),
                Choice {
                    candidate: Candidate {
                        text: self.code.clone(),
                        comment: String::new(),
                    },
                    used: self.code.len(),
                    exact: false,
                },
            );
        }
        let available = self.expansion_budget();
        self.choices
            .retain(|item| item.candidate.text.encode_utf16().count() <= available + item.used);
    }

    fn expansion_budget(&self) -> usize {
        // Count both forms of every segment so undo is always possible.
        MAX_CODE
            - self.code.len()
            - self
                .segments
                .iter()
                .map(|(s, text)| s.len().max(text.encode_utf16().count()))
                .sum::<usize>()
    }

    fn mixed(&self) -> bool {
        self.code.bytes().any(|ch| ch.is_ascii_uppercase())
    }

    fn accepts_semicolon(&self) -> bool {
        let Some(scheme) = &self.scheme else {
            return false;
        };
        let head = self.code[..self.cursor]
            .rsplit('\'')
            .next()
            .unwrap_or_default();
        head.len() % 2 == 1
            && scheme
                .decode(&format!("{};", &head[head.len() - 1..]))
                .is_some()
    }

    fn insert(&mut self, ch: char) {
        if self.expansion_budget() > 0 {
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

    pub(super) fn menu_target(&self, row: u8) -> Option<crate::MenuTarget<'_>> {
        let index = usize::from(row.checked_sub(1)?);
        if index >= self.size || !self.segments.is_empty() || self.singles {
            return None;
        }
        let item = self
            .choices
            .get(self.active / self.size * self.size + index)?;
        if !item.exact || item.used != self.code.len() {
            return None;
        }
        let word = &item.candidate.text;
        Some(crate::MenuTarget {
            code: &self.code,
            word,
            pinned: self
                .pins
                .get(&self.code)
                .is_some_and(|words| words.contains(word)),
            learned: self
                .counts
                .as_ref()
                .is_some_and(|counts| counts.contains_key(word)),
        })
    }

    pub(super) fn refresh_ranking(
        &mut self,
        pins: Arc<crate::PinnedWords>,
        counts: Arc<Frequencies>,
    ) -> Option<Update> {
        if self.is_idle() || self.singles || self.v_mode() {
            return None;
        }
        let active = self.active;
        self.pins = pins;
        self.counts = self.counts.is_some().then_some(counts);
        self.refresh();
        self.active = active.min(self.choices.len().saturating_sub(1));
        Some(self.update(true, None, 0))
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

    fn v_key(&mut self, key: KeyEvent) -> Option<KeyKind> {
        use KeyKind::*;
        let digit = match key.kind {
            Digit(n @ 0..=9) => Some(n),
            Char(c @ '0'..='9') => Some(c as u8 - b'0'),
            _ => None,
        };
        if let Some(n) = digit
            && self.number_select
            && n != 0
        {
            return Some(Choose(n));
        }
        let insert = match key.kind {
            Char(ch @ ('.' | ':' | '-' | '+' | '*' | '/' | '(' | ')')) => Some(ch),
            _ => digit.map(|n| char::from(b'0' + n)),
        };
        if let Some(ch) = insert {
            // Show one overflow unit as an invalid expression. Never offer a
            // stale numeric result for an expression the user kept typing.
            if self.code.len() <= crate::v_mode::MAX_PAYLOAD + 1 && self.cursor > 0 {
                self.insert(ch);
            }
            return None;
        }
        let kind = self.keys.resolve(key);
        match kind {
            Up | Down | PageUp | PageDown if !self.choices.is_empty() => self.number_select = true,
            Left | Right => self.number_select = false,
            _ => {}
        }
        Some(kind)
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
            Input::Key(key)
                if !self.v_mode()
                    && let Some(ch) = address_char(&self.code, self.cursor, key.kind) =>
            {
                self.insert(ch);
                consumed = true;
            }
            Input::Key(key) if key.kind == KeyKind::Char(';') && self.accepts_semicolon() => {
                self.insert(';');
                consumed = true;
            }
            Input::Key(key) => {
                consumed = true;
                let v_mode = self.v_mode();
                let kind = if v_mode {
                    self.v_key(key)
                } else {
                    Some(self.keys.resolve(key))
                };
                if let Some(kind) = kind {
                    match kind {
                        KeyKind::Left if v_mode && self.cursor == 1 => {}
                        KeyKind::Backspace if v_mode && self.cursor == 1 => self.reset(),
                        KeyKind::Space if v_mode && self.choices.is_empty() => {}
                        KeyKind::Char(ch)
                            if ch.is_ascii_alphabetic() || (ch == '\'' && self.cursor > 0) =>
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
                        KeyKind::Char(ch @ ('[' | ']')) if self.keys.bracket_select => {
                            if let Some(choice) = self.choices.get(self.active) {
                                let rendered = self.render(&choice.candidate.text);
                                let mut chars = rendered.chars();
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
                        KeyKind::Char(ch)
                            if ch.is_ascii_punctuation() || matches!(ch, '《' | '》') =>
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
                        KeyKind::Digit(0) if self.mixed() => {}
                        KeyKind::Digit(0) => {
                            let mut choices = if let Some(scheme) = &self.scheme {
                                Reading::decode(scheme, &self.code)
                                    .choices(scheme, &self.code, self.fuzzy, true)
                            } else {
                                single_characters(&self.code)
                            };
                            let available = self.expansion_budget();
                            choices.retain(|item| {
                                item.candidate.text.encode_utf16().count() <= available + item.used
                            });
                            if !choices.is_empty() {
                                self.singles = true;
                                self.choices = choices;
                                self.active = 0;
                            }
                        }
                        KeyKind::Backspace
                            if !self.segments.is_empty()
                                && (self.cursor == 0
                                    || (!address(&self.code) && !self.mixed())) =>
                        {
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
                            self.active =
                                (self.active + 1).min(self.choices.len().saturating_sub(1))
                        }
                        KeyKind::PageUp if self.active >= self.size => {
                            self.active = (self.active / self.size - 1) * self.size
                        }
                        KeyKind::PageDown
                            if (self.active / self.size + 1) * self.size < self.choices.len() =>
                        {
                            self.active = (self.active / self.size + 1) * self.size;
                        }
                        KeyKind::PageUp
                        | KeyKind::PageDown
                        | KeyKind::Backspace
                        | KeyKind::Delete => {}
                        KeyKind::Space if !self.choices.is_empty() => {
                            commit = self.select(self.active)
                        }
                        KeyKind::Space | KeyKind::Enter => {
                            commit = Some(self.confirmed() + &self.code);
                            self.reset();
                        }
                        KeyKind::Digit(n @ 1..=9) | KeyKind::Choose(n @ 1..=9) => {
                            if usize::from(n) <= self.size {
                                commit = self.select(
                                    self.active / self.size * self.size + usize::from(n) - 1,
                                );
                            }
                        }
                        _ => consumed = false,
                    }
                }
            }
        }
        if self.is_idle() {
            self.counts = None;
        }
        self.update(consumed, commit, commit_cursor_back)
    }

    fn update(&self, consumed: bool, commit: Option<String>, commit_cursor_back: usize) -> Update {
        let page = self.active / self.size;
        let mut prefix = self.confirmed();
        if self.traditional && !prefix.is_empty() {
            prefix = self.render(&prefix);
        }
        Update {
            consumed,
            commit: if self.traditional {
                commit.map(|text| self.render(&text))
            } else {
                commit
            },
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
                .map(|c| Candidate {
                    text: self.render(&c.candidate.text),
                    comment: c.candidate.comment.clone(),
                })
                .collect(),
        }
    }

    fn render(&self, text: &str) -> String {
        if self.traditional {
            crate::traditional::convert(text)
        } else {
            text.to_owned()
        }
    }
}
