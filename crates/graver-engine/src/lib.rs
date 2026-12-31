//! Composition sessions.
//!
//! [`Engine::pinyin`] is the offline Chinese input session. [`Engine::new`]
//! preserves the legacy latin-buffer protocol for older clients.
//!
//! This crate must stay free of Win32 and UI dependencies so the out-of-process
//! service can own the scaffold, and the in-process TSF DLL does not have to.

#![forbid(unsafe_code)]

use std::{collections::BTreeMap, sync::Arc};

pub use dictionary::FuzzyPairs;
pub use phrases::PhraseBook;
pub use pinyin::KeyBindings;
pub use punctuation::Punctuation;
pub use shuangpin::ShuangpinScheme;

mod dictionary;
mod phrases;
mod pinyin;
pub mod pinyin_min;
mod punctuation;
pub mod shuangpin;
pub mod traditional;
pub mod v_mode;

/// Counts for explicitly confirmed entries of the offline dictionary only.
pub type Frequencies = BTreeMap<String, u32>;
pub type PinnedWords = BTreeMap<String, Vec<String>>;
pub type DictionaryWords = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuTarget<'a> {
    pub code: &'a str,
    pub word: &'a str,
    pub pinned: bool,
    pub learned: bool,
}

const MAX_PREEDIT_UTF16: usize = 512;

/// Identifier of the scaffold schema used by [`Engine`]. It buffers characters
/// and commits them. It is not [`pinyin_min`].
pub const SCHEMA_ID: &str = "latin-buffer";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Char(char),
    Backspace,
    Escape,
    Space,
    Enter,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    PanelPageUp,
    PanelPageDown,
    Tab,
    Delete,
    /// `1` through `9` select a candidate once a schema provides them.
    Digit(u8),
    Choose(u8),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub kind: KeyKind,
    pub modifiers: Modifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Key(KeyEvent),
    /// Drop the current composition without committing it.
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub preedit: String,
    pub candidates: Vec<Candidate>,
    pub selected: usize,
    pub page: usize,
    pub pages: usize,
    /// UTF-16 units from the start of the displayed preedit.
    pub cursor: usize,
    /// Text to insert into the focused application. Present only on the event that commits.
    pub commit: Option<String>,
    /// UTF-16 units to move back from the end of the committed text, e.g. inside a pair.
    pub commit_cursor_back: usize,
    /// `false` means the host should keep the key.
    pub consumed: bool,
}

#[derive(Debug, Default)]
pub struct Engine {
    preedit: String,
    pinyin: Option<pinyin::Pinyin>,
    recent: Option<(String, u64, std::time::Instant)>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pinyin() -> Self {
        Self {
            pinyin: Some(pinyin::Pinyin::default()),
            ..Self::default()
        }
    }

    pub fn configure_pinyin(&mut self, size: usize, correct_gn: bool, fuzzy_retroflex: bool) {
        if let Some(pinyin) = &mut self.pinyin {
            pinyin.configure(size, correct_gn, fuzzy_retroflex);
        }
    }

    pub fn set_fuzzy_pairs(&mut self, pairs: FuzzyPairs) {
        if let Some(pinyin) = &mut self.pinyin {
            pinyin.fuzzy = pairs;
        }
    }

    pub fn set_key_bindings(&mut self, bindings: KeyBindings) {
        if let Some(pinyin) = &mut self.pinyin {
            pinyin.keys = bindings;
        }
    }

    pub fn key_bindings(&self) -> Option<KeyBindings> {
        self.pinyin.as_ref().map(|p| p.keys)
    }

    pub fn set_shuangpin(&mut self, scheme: Option<Arc<ShuangpinScheme>>) {
        if let Some(pinyin) = &mut self.pinyin
            && self.preedit.is_empty()
        {
            pinyin.scheme = scheme;
        }
    }

    pub fn shuangpin(&self) -> Option<&ShuangpinScheme> {
        self.pinyin.as_ref()?.scheme.as_deref()
    }

    /// Reapplying the same settings preserves quote and number context.
    pub fn set_punctuation(&mut self, options: Punctuation) {
        if let Some(pinyin) = &mut self.pinyin {
            pinyin.punctuation.configure(options);
        }
    }

    /// Pin one immutable user dictionary for the duration of a composition.
    pub fn set_phrases(&mut self, phrases: Arc<PhraseBook>) {
        if self.preedit.is_empty()
            && let Some(pinyin) = &mut self.pinyin
        {
            pinyin.phrases = phrases;
        }
    }

    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    pub fn set_traditional(&mut self, enabled: bool) {
        if let Some(pinyin) = &mut self.pinyin
            && self.preedit.is_empty()
        {
            pinyin.traditional = enabled;
        }
    }

    pub fn set_pinned(&mut self, pins: Arc<PinnedWords>) {
        if let Some(pinyin) = &mut self.pinyin
            && self.preedit.is_empty()
        {
            pinyin.pins = pins;
        }
    }

    pub fn set_dictionaries(&mut self, words: Arc<DictionaryWords>) {
        if let Some(pinyin) = &mut self.pinyin
            && self.preedit.is_empty()
        {
            pinyin.dictionaries = words;
        }
    }

    pub fn in_v_mode(&self) -> bool {
        self.pinyin.as_ref().is_some_and(|p| p.v_mode())
    }

    pub fn number_select(&self) -> bool {
        self.pinyin.as_ref().is_some_and(|p| p.number_select)
    }

    /// Resolve a one-based page row against the current unconverted reading.
    pub fn menu_target(&self, row: u8) -> Option<MenuTarget<'_>> {
        self.pinyin.as_ref()?.menu_target(row)
    }

    pub fn refresh_ranking(
        &mut self,
        pins: Arc<PinnedWords>,
        counts: Arc<Frequencies>,
    ) -> Option<Update> {
        self.pinyin.as_mut()?.refresh_ranking(pins, counts)
    }

    /// The storage token distinguishes a word from a later re-learning after
    /// a clear or deletion. Time is supplied by the session, never by IPC.
    pub fn learned_at(&mut self, word: String, token: u64, now: std::time::Instant) {
        self.recent = Some((word, token, now));
    }

    pub fn can_undo_learning(&self) -> bool {
        self.recent.is_some()
    }

    pub fn undo_learning_at(&mut self, now: std::time::Instant) -> Option<(String, u64)> {
        let (word, token, committed) = self.recent.take()?;
        (now.checked_duration_since(committed)? <= std::time::Duration::from_secs(3))
            .then_some((word, token))
    }

    pub fn set_learning(&mut self, counts: Option<Arc<Frequencies>>, fixed_first: bool) {
        if self.preedit.is_empty()
            && let Some(pinyin) = &mut self.pinyin
        {
            pinyin.counts = counts;
            pinyin.fixed_first = fixed_first;
        }
    }

    /// Only the last key can yield an observation. Literal commits, user
    /// phrases, partial conversions and generated sentences are not words.
    pub fn take_selected_word(&mut self) -> Option<String> {
        self.pinyin.as_mut()?.selected_word.take()
    }

    pub fn handle(&mut self, input: Input) -> Update {
        self.recent = None;
        if let Some(pinyin) = &mut self.pinyin {
            let update = pinyin.handle(input);
            self.preedit.clone_from(&update.preedit);
            return update;
        }
        match input {
            Input::Reset => {
                self.preedit.clear();
                self.snapshot(false, None)
            }
            Input::Key(event) => self.handle_key(event),
        }
    }

    fn handle_key(&mut self, event: KeyEvent) -> Update {
        if event.modifiers.ctrl || event.modifiers.alt {
            return self.snapshot(false, None);
        }

        match event.kind {
            KeyKind::Char(ch) if !ch.is_control() => {
                if self.preedit.encode_utf16().count() + ch.len_utf16() <= MAX_PREEDIT_UTF16 {
                    self.preedit.push(ch);
                }
                self.snapshot(true, None)
            }
            KeyKind::Backspace if !self.preedit.is_empty() => {
                self.preedit.pop();
                self.snapshot(true, None)
            }
            KeyKind::Escape if !self.preedit.is_empty() => {
                self.preedit.clear();
                self.snapshot(true, None)
            }
            KeyKind::Space | KeyKind::Enter if !self.preedit.is_empty() => {
                let text = std::mem::take(&mut self.preedit);
                self.snapshot(true, Some(text))
            }
            _ => self.snapshot(false, None),
        }
    }

    fn snapshot(&self, consumed: bool, commit: Option<String>) -> Update {
        Update {
            preedit: self.preedit.clone(),
            candidates: Vec::new(),
            selected: 0,
            page: 0,
            pages: 0,
            cursor: self.preedit.encode_utf16().count(),
            commit,
            commit_cursor_back: 0,
            consumed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(kind: KeyKind) -> Input {
        Input::Key(KeyEvent {
            kind,
            modifiers: Modifiers::default(),
        })
    }

    fn modified(kind: KeyKind, modifiers: Modifiers) -> Input {
        Input::Key(KeyEvent { kind, modifiers })
    }

    #[test]
    fn latin_buffer_respects_the_utf16_limit_without_splitting_a_scalar() {
        let mut engine = Engine::new();
        for _ in 0..600 {
            engine.handle(key(KeyKind::Char('a')));
        }
        assert_eq!(engine.preedit().len(), 512);
        engine.handle(key(KeyKind::Backspace));
        let astral = KeyKind::Char('\u{20000}');
        assert_eq!(engine.handle(key(astral)).cursor, 511);
        engine.handle(key(KeyKind::Backspace));
        assert_eq!(engine.handle(key(astral)).cursor, 512);
        let text = engine.handle(key(KeyKind::Enter)).commit.unwrap();
        assert_eq!(text.encode_utf16().count(), 512);
        assert!(text.ends_with('\u{20000}'));
    }

    #[test]
    fn characters_compose_until_space_commits() {
        let mut engine = Engine::new();
        let first = engine.handle(key(KeyKind::Char('n')));
        assert_eq!(first.preedit, "n");
        assert!(first.commit.is_none());
        assert!(first.consumed);

        engine.handle(key(KeyKind::Char('i')));
        let committed = engine.handle(key(KeyKind::Space));
        assert_eq!(committed.commit.as_deref(), Some("ni"));
        assert_eq!(committed.preedit, "");
        assert!(engine.preedit().is_empty());

        let passed = engine.handle(key(KeyKind::Space));
        assert!(!passed.consumed);
        assert!(passed.commit.is_none());
    }

    #[test]
    fn backspace_and_escape_only_apply_while_composing() {
        let mut engine = Engine::new();
        assert!(!engine.handle(key(KeyKind::Backspace)).consumed);
        assert!(!engine.handle(key(KeyKind::Escape)).consumed);

        engine.handle(key(KeyKind::Char('你')));
        engine.handle(key(KeyKind::Char('好')));
        let trimmed = engine.handle(key(KeyKind::Backspace));
        assert_eq!(trimmed.preedit, "你");
        assert!(trimmed.consumed);

        let cleared = engine.handle(key(KeyKind::Escape));
        assert_eq!(cleared.preedit, "");
        assert!(cleared.commit.is_none());
    }

    #[test]
    fn shortcuts_pass_through() {
        let mut engine = Engine::new();
        engine.handle(key(KeyKind::Char('a')));
        let update = engine.handle(modified(
            KeyKind::Backspace,
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        ));
        assert!(!update.consumed);
        assert_eq!(engine.preedit(), "a");
    }

    #[test]
    fn punctuation_and_width_ignore_ctrl_and_alt_but_accept_shifted_symbols() {
        for modifiers in [
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
        ] {
            let mut e = Engine::pinyin();
            e.set_punctuation(Punctuation {
                full_width: true,
                auto_pair_punctuation: true,
                ..Punctuation::default()
            });
            for kind in [
                KeyKind::Char('('),
                KeyKind::Char('a'),
                KeyKind::Digit(2),
                KeyKind::Space,
            ] {
                let update = e.handle(modified(kind, modifiers));
                assert!(!update.consumed && update.commit.is_none());
                assert_eq!(update.commit_cursor_back, 0);
                assert!(update.preedit.is_empty());
            }

            e.set_punctuation(Punctuation::default());
            e.handle(modified(KeyKind::Digit(3), modifiers));
            assert_eq!(
                e.handle(key(KeyKind::Char('.'))).commit.as_deref(),
                Some("。")
            );
            let mut shown = e.handle(key(KeyKind::Char('n')));
            shown.consumed = false;
            for ch in [';', '!', '"'] {
                assert_eq!(e.handle(modified(KeyKind::Char(ch), modifiers)), shown);
            }
            let shifted = Modifiers {
                shift: true,
                ..Modifiers::default()
            };
            let result = e.handle(modified(KeyKind::Char('"'), shifted));
            assert_eq!(result.commit, Some(shown.candidates[0].text.clone() + "“"));
        }
    }

    #[test]
    fn latin_buffer_ignores_punctuation_options() {
        let mut e = Engine::new();
        e.set_punctuation(Punctuation {
            full_width: true,
            auto_pair_punctuation: true,
            ..Punctuation::default()
        });
        for ch in "(a1.".chars() {
            assert!(e.handle(key(KeyKind::Char(ch))).commit.is_none());
        }
        let result = e.handle(key(KeyKind::Space));
        assert_eq!(result.commit.as_deref(), Some("(a1."));
        assert_eq!(result.commit_cursor_back, 0);
    }

    #[test]
    fn reset_discards_without_committing() {
        let mut engine = Engine::new();
        engine.handle(key(KeyKind::Char('a')));
        let update = engine.handle(Input::Reset);
        assert!(update.commit.is_none());
        assert_eq!(update.preedit, "");
        assert!(!update.consumed);
    }

    #[test]
    fn navigation_is_not_consumed_yet() {
        let mut engine = Engine::new();
        let update = engine.handle(key(KeyKind::Digit(1)));
        assert!(!update.consumed);
        assert!(update.candidates.is_empty());
    }

    #[test]
    fn scaffold_schema_still_commits_raw_letters() {
        assert_eq!(SCHEMA_ID, "latin-buffer");
        let mut engine = Engine::new();
        for ch in ['n', 'i', 'h', 'a', 'o'] {
            let update = engine.handle(key(KeyKind::Char(ch)));
            assert!(update.candidates.is_empty());
            assert!(update.commit.is_none());
        }
        let committed = engine.handle(key(KeyKind::Space));
        assert_eq!(committed.commit.as_deref(), Some("nihao"));
        assert!(committed.candidates.is_empty());
        assert_eq!(committed.preedit, "");
    }
}
