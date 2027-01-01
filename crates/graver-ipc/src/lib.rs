//! Process boundary between the in-process text service and `graver-service`.
//!
//! Frames are a little-endian `u32` byte length followed by UTF-8 JSON.
//! [`PIPE_NAME`] and [`PIPE_NAME_SHORT`] are the Win32 and .NET prefixes.
//! Append `.<user SID>` for production, then `.Test.<id>` for isolated tests.
//!

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const PROTOCOL_VERSION: u32 = 1;
pub const PIPE_NAME: &str = r"\\.\pipe\Graver";
pub const PIPE_NAME_SHORT: &str = "Graver";
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("frame is empty")]
    Empty,
    #[error("frame length {0} exceeds {1}")]
    TooLarge(usize, usize),
    #[error("connection closed before the frame finished")]
    UnexpectedEof,
    #[error("invalid json: {0}")]
    Json(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping {
        v: u32,
        id: u64,
    },
    StartPinyin {
        v: u32,
        id: u64,
    },
    GetSettings {
        v: u32,
        id: u64,
    },
    ExportConfig {
        v: u32,
        id: u64,
    },
    ImportConfig {
        v: u32,
        id: u64,
        #[serde(default)]
        source: String,
    },
    ListDictionaries {
        v: u32,
        id: u64,
    },
    InstallDictionary {
        v: u32,
        id: u64,
        #[serde(default)]
        name: String,
        #[serde(default)]
        source: String,
    },
    EnableDictionary {
        v: u32,
        id: u64,
        #[serde(default)]
        name: String,
        #[serde(default)]
        enabled: bool,
    },
    DeleteDictionary {
        v: u32,
        id: u64,
        #[serde(default)]
        name: String,
    },
    SaveSettings {
        v: u32,
        id: u64,
        settings: Settings,
    },
    ResetSettings {
        v: u32,
        id: u64,
    },
    LearningCount {
        v: u32,
        id: u64,
    },
    ClearLearning {
        v: u32,
        id: u64,
    },
    ListLearning {
        v: u32,
        id: u64,
    },
    DeleteLearning {
        v: u32,
        id: u64,
        #[serde(default)]
        word: String,
    },
    GetPinned {
        v: u32,
        id: u64,
    },
    SavePinned {
        v: u32,
        id: u64,
        #[serde(default)]
        revision: u64,
        #[serde(default)]
        entries: Vec<PinnedEntry>,
    },
    GetPhrases {
        v: u32,
        id: u64,
    },
    SavePhrases {
        v: u32,
        id: u64,
        revision: u64,
        source: String,
    },
    GetShuangpin {
        v: u32,
        id: u64,
        #[serde(default = "custom")]
        scheme: SchemeId,
    },
    SaveShuangpin {
        v: u32,
        id: u64,
        #[serde(default)]
        revision: u64,
        #[serde(default)]
        source: String,
        #[serde(default)]
        validate_only: bool,
    },
    Reset {
        v: u32,
        id: u64,
    },
    Deactivate {
        v: u32,
        id: u64,
    },
    Key {
        v: u32,
        id: u64,
        key: KeyMessage,
    },
}

impl Request {
    pub fn version(&self) -> u32 {
        match self {
            Self::Ping { v, .. }
            | Self::StartPinyin { v, .. }
            | Self::GetSettings { v, .. }
            | Self::ExportConfig { v, .. }
            | Self::ImportConfig { v, .. }
            | Self::ListDictionaries { v, .. }
            | Self::InstallDictionary { v, .. }
            | Self::EnableDictionary { v, .. }
            | Self::DeleteDictionary { v, .. }
            | Self::SaveSettings { v, .. }
            | Self::ResetSettings { v, .. }
            | Self::LearningCount { v, .. }
            | Self::ClearLearning { v, .. }
            | Self::ListLearning { v, .. }
            | Self::DeleteLearning { v, .. }
            | Self::GetPinned { v, .. }
            | Self::SavePinned { v, .. }
            | Self::GetPhrases { v, .. }
            | Self::SavePhrases { v, .. }
            | Self::GetShuangpin { v, .. }
            | Self::SaveShuangpin { v, .. }
            | Self::Reset { v, .. }
            | Self::Deactivate { v, .. }
            | Self::Key { v, .. } => *v,
        }
    }

    pub fn id(&self) -> u64 {
        match self {
            Self::Ping { id, .. }
            | Self::StartPinyin { id, .. }
            | Self::GetSettings { id, .. }
            | Self::ExportConfig { id, .. }
            | Self::ImportConfig { id, .. }
            | Self::ListDictionaries { id, .. }
            | Self::InstallDictionary { id, .. }
            | Self::EnableDictionary { id, .. }
            | Self::DeleteDictionary { id, .. }
            | Self::SaveSettings { id, .. }
            | Self::ResetSettings { id, .. }
            | Self::LearningCount { id, .. }
            | Self::ClearLearning { id, .. }
            | Self::ListLearning { id, .. }
            | Self::DeleteLearning { id, .. }
            | Self::GetPinned { id, .. }
            | Self::SavePinned { id, .. }
            | Self::GetPhrases { id, .. }
            | Self::SavePhrases { id, .. }
            | Self::GetShuangpin { id, .. }
            | Self::SaveShuangpin { id, .. }
            | Self::Reset { id, .. }
            | Self::Deactivate { id, .. }
            | Self::Key { id, .. } => *id,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DictionaryInfo {
    pub name: String,
    pub count: usize,
    pub enabled: bool,
}

pub fn valid_dictionary_name(name: &str) -> bool {
    (1..=48).contains(&name.encode_utf16().count())
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-'))
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PinnedEntry {
    pub code: String,
    pub word: String,
}

pub fn valid_pins(entries: &[PinnedEntry]) -> bool {
    let mut seen = std::collections::HashSet::new();
    entries.len() <= 1024
        && entries.iter().all(|entry| {
            (1..=64).contains(&entry.code.len())
                && entry.code.starts_with(|ch: char| ch.is_ascii_lowercase())
                && entry
                    .code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || matches!(b, b';' | b'\''))
                && !entry.word.trim().is_empty()
                && entry.word.encode_utf16().count() <= 32
                && !entry.word.chars().any(char::is_control)
                && seen.insert((&entry.code, &entry.word))
        })
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LearnedEntry {
    pub word: String,
    pub count: u32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    #[default]
    FullPinyin,
    Shuangpin,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SchemeId {
    #[default]
    Xiaohe,
    Ms2003,
    Ziranma,
    Sougou,
    Abc,
    Custom,
}

fn custom() -> SchemeId {
    SchemeId::Custom
}

impl SchemeId {
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Xiaohe,
            Self::Ms2003,
            Self::Ziranma,
            Self::Sougou,
            Self::Abc,
            Self::Custom,
        ]
        .into_iter()
        .find(|scheme| scheme.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Xiaohe => "xiaohe",
            Self::Ms2003 => "ms2003",
            Self::Ziranma => "ziranma",
            Self::Sougou => "sougou",
            Self::Abc => "abc",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub page_size: u8,
    pub vertical: bool,
    pub correct_gn: bool,
    pub fuzzy_retroflex: bool,
    #[serde(default)]
    pub learn: bool,
    #[serde(default)]
    pub fixed_first: bool,
    #[serde(default = "enabled")]
    pub chinese_punctuation: bool,
    #[serde(default)]
    pub full_width: bool,
    #[serde(default)]
    pub auto_pair_punctuation: bool,
    #[serde(default = "enabled")]
    pub page_pgup_pgdn: bool,
    #[serde(default = "enabled")]
    pub page_minus_equal: bool,
    #[serde(default)]
    pub page_comma_period: bool,
    #[serde(default)]
    pub page_brackets: bool,
    #[serde(default)]
    pub page_tab: bool,
    #[serde(default = "enabled")]
    pub bracket_select: bool,
    #[serde(default)]
    pub second_third_semicolon_quote: bool,
    #[serde(default)]
    pub fuzzy: FuzzyPairs,
    #[serde(default)]
    pub input_mode: InputMode,
    #[serde(default)]
    pub shuangpin_scheme: SchemeId,
    #[serde(default)]
    pub traditional: bool,
}

fn enabled() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            page_size: 5,
            vertical: false,
            correct_gn: false,
            fuzzy_retroflex: false,
            learn: false,
            fixed_first: false,
            chinese_punctuation: true,
            full_width: false,
            auto_pair_punctuation: false,
            page_pgup_pgdn: true,
            page_minus_equal: true,
            page_comma_period: false,
            page_brackets: false,
            page_tab: false,
            bracket_select: true,
            second_third_semicolon_quote: false,
            fuzzy: FuzzyPairs::default(),
            input_mode: InputMode::FullPinyin,
            shuangpin_scheme: SchemeId::Xiaohe,
            traditional: false,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(3..=9).contains(&self.page_size) {
            return Err("每页候选数必须在 3 到 9 之间。");
        }
        if self.page_brackets && self.bracket_select {
            return Err("方括号不能同时用于翻页和以词定字。");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMessage {
    #[serde(flatten)]
    pub kind: KeyKindMessage,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyKindMessage {
    Char {
        ch: char,
    },
    Backspace,
    UndoLearning,
    Choose {
        #[serde(default)]
        n: u8,
    },
    Pin {
        #[serde(default)]
        n: u8,
    },
    Unpin {
        #[serde(default)]
        n: u8,
    },
    Forget {
        #[serde(default)]
        n: u8,
    },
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
    Digit {
        n: u8,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateMessage {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_pin: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub learned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Response {
    ConfigPackage {
        v: u32,
        id: u64,
        #[serde(default)]
        source: String,
    },
    Dictionaries {
        v: u32,
        id: u64,
        #[serde(default)]
        entries: Vec<DictionaryInfo>,
    },
    Pinned {
        v: u32,
        id: u64,
        #[serde(default)]
        revision: u64,
        #[serde(default)]
        entries: Vec<PinnedEntry>,
        #[serde(default)]
        recovered: bool,
    },
    Learned {
        v: u32,
        id: u64,
        #[serde(default)]
        entries: Vec<LearnedEntry>,
    },
    Shuangpin {
        v: u32,
        id: u64,
        #[serde(default)]
        revision: u64,
        #[serde(default)]
        source: String,
        #[serde(default)]
        recovered: bool,
    },
    Learning {
        v: u32,
        id: u64,
        count: usize,
    },
    Phrases {
        v: u32,
        id: u64,
        revision: u64,
        source: String,
        recovered: bool,
    },
    Settings {
        v: u32,
        id: u64,
        settings: Settings,
        recovered: bool,
    },
    Pong {
        v: u32,
        id: u64,
    },
    Update {
        v: u32,
        id: u64,
        preedit: String,
        candidates: Vec<CandidateMessage>,
        #[serde(default)]
        selected: usize,
        #[serde(default)]
        page: usize,
        #[serde(default)]
        pages: usize,
        #[serde(default)]
        cursor: usize,
        #[serde(default)]
        vertical: bool,
        // An old peer cannot handle new idle keys. Do not infer support
        // from the defaults used for local settings files.
        #[serde(default)]
        chinese_punctuation: bool,
        #[serde(default)]
        full_width: bool,
        #[serde(default)]
        auto_pair_punctuation: bool,
        #[serde(default = "enabled")]
        page_pgup_pgdn: bool,
        #[serde(default = "enabled")]
        page_minus_equal: bool,
        #[serde(default)]
        page_comma_period: bool,
        #[serde(default)]
        page_brackets: bool,
        #[serde(default)]
        page_tab: bool,
        #[serde(default = "enabled")]
        bracket_select: bool,
        #[serde(default)]
        second_third_semicolon_quote: bool,
        #[serde(default)]
        input_mode: InputMode,
        #[serde(default)]
        shuangpin_scheme: SchemeId,
        #[serde(default)]
        traditional: bool,
        #[serde(default)]
        can_undo_learning: bool,
        #[serde(default)]
        v_mode: bool,
        #[serde(default)]
        number_select: bool,
        commit: Option<String>,
        #[serde(default)]
        commit_cursor_back: usize,
        consumed: bool,
    },
    Error {
        v: u32,
        id: u64,
        message: String,
    },
}

#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending(&self) -> usize {
        self.buf.len()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, ProtocolError> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            if self.buf.len() < 4 {
                break;
            }
            let len = u32::from_le_bytes(self.buf[..4].try_into().expect("4 bytes")) as usize;
            if len == 0 {
                self.buf.clear();
                return Err(ProtocolError::Empty);
            }
            if len > MAX_FRAME_LEN {
                self.buf.clear();
                return Err(ProtocolError::TooLarge(len, MAX_FRAME_LEN));
            }
            if self.buf.len() < 4 + len {
                break;
            }
            let payload = self.buf[4..4 + len].to_vec();
            self.buf.drain(..4 + len);
            frames.push(payload);
        }
        Ok(frames)
    }
}

pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.is_empty() {
        return Err(ProtocolError::Empty);
    }
    if payload.len() > MAX_FRAME_LEN {
        return Err(ProtocolError::TooLarge(payload.len(), MAX_FRAME_LEN));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn encode_request(request: &Request) -> Result<Vec<u8>, ProtocolError> {
    let payload =
        serde_json::to_vec(request).map_err(|err| ProtocolError::Json(err.to_string()))?;
    encode_frame(&payload)
}

pub fn encode_response(response: &Response) -> Result<Vec<u8>, ProtocolError> {
    let payload =
        serde_json::to_vec(response).map_err(|err| ProtocolError::Json(err.to_string()))?;
    encode_frame(&payload)
}

pub fn decode_request(payload: &[u8]) -> Result<Request, ProtocolError> {
    serde_json::from_slice(payload).map_err(|err| ProtocolError::Json(err.to_string()))
}

pub fn decode_response(payload: &[u8]) -> Result<Response, ProtocolError> {
    serde_json::from_slice(payload).map_err(|err| ProtocolError::Json(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_names_match() {
        assert!(PIPE_NAME.ends_with(PIPE_NAME_SHORT));
    }

    #[test]
    fn settings_ping_roundtrips() {
        let payload = br#"{"v":1,"id":1,"op":"ping"}"#;
        let request = decode_request(payload).unwrap();
        assert_eq!(request, Request::Ping { v: 1, id: 1 });

        let response = Response::Pong { v: 1, id: 1 };
        let json = serde_json::to_string(&response).unwrap();
        assert!(json.contains("\"op\":\"pong\""));
    }

    #[test]
    fn old_candidates_expose_no_actions_and_missing_indices_use_no_row() {
        let old: CandidateMessage = serde_json::from_str(r#"{"text":"时"}"#).unwrap();
        assert!(!old.can_pin && !old.pinned && !old.learned);
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"text":"时"}"#);
        let request =
            decode_request(br#"{"op":"key","v":1,"id":4,"key":{"kind":"forget"}}"#).unwrap();
        assert!(matches!(
            request,
            Request::Key {
                key: KeyMessage {
                    kind: KeyKindMessage::Forget { n: 0 },
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn dictionary_and_config_messages_have_no_arbitrary_paths() {
        for name in [
            "",
            "../file",
            "x.txt",
            "one/two",
            "a:b",
            "a\\b",
            "a\n",
            &"长".repeat(49),
        ] {
            assert!(!valid_dictionary_name(name));
        }
        for name in ["医学", "engine_2", "A-1", &"长".repeat(48)] {
            assert!(valid_dictionary_name(name));
        }
        let frames = [
            Request::InstallDictionary {
                v: 1,
                id: 1,
                name: "医学".into(),
                source: "xue\t穴\t12".into(),
            },
            Request::EnableDictionary {
                v: 1,
                id: 2,
                name: "医学".into(),
                enabled: false,
            },
            Request::DeleteDictionary {
                v: 1,
                id: 3,
                name: "医学".into(),
            },
            Request::ImportConfig {
                v: 1,
                id: 4,
                source: "{\"schema_version\":1}".into(),
            },
            Request::ExportConfig { v: 1, id: 5 },
            Request::ListDictionaries { v: 1, id: 6 },
        ];
        for (index, request) in frames.into_iter().enumerate() {
            assert_eq!(request.id(), index as u64 + 1);
            assert_eq!(request.version(), 1);
            assert_eq!(
                decode_request(&encode_request(&request).unwrap()[4..]).unwrap(),
                request
            );
        }
    }

    #[test]
    fn pinned_pairs_are_ordered_unique_and_bounded_in_host_units() {
        let entry = |code: &str, word: &str| PinnedEntry {
            code: code.into(),
            word: word.into(),
        };
        let mut entries = vec![
            entry("shi", "时"),
            entry("shi", "是"),
            entry("us", "时"),
            entry("bzj;", "北京"),
        ];
        assert!(valid_pins(&entries));
        let encoded = encode_request(&Request::SavePinned {
            v: 1,
            id: 8,
            revision: 9,
            entries: entries.clone(),
        })
        .unwrap();
        assert!(
            matches!(decode_request(&encoded[4..]).unwrap(),Request::SavePinned{entries:got,revision:9,..} if got==entries)
        );
        entries.push(entries[0].clone());
        assert!(!valid_pins(&entries));
        for item in [
            entry("a", ""),
            entry("a", "a\n"),
            entry("a", &"𠀀".repeat(17)),
            entry("!", "字"),
            entry(&"a".repeat(65), "字"),
        ] {
            assert!(!valid_pins(&[item]));
        }
    }

    #[test]
    fn shuangpin_wire_names_and_validation_are_explicit() {
        let request = decode_request(br#"{"op":"get_shuangpin","v":1,"id":17}"#).unwrap();
        assert!(matches!(
            request,
            Request::GetShuangpin {
                scheme: SchemeId::Custom,
                ..
            }
        ));
        let save = decode_request(br#"{"op":"save_shuangpin","v":1,"id":18,"revision":9,"source":"test","validate_only":true}"#).unwrap();
        assert_eq!((save.version(), save.id()), (1, 18));
        assert!(matches!(
            save,
            Request::SaveShuangpin {
                validate_only: true,
                revision: 9,
                ..
            }
        ));
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(value["input_mode"], "full_pinyin");
        assert_eq!(value["shuangpin_scheme"], "xiaohe");
        value["input_mode"] = "shuangpin".into();
        for id in ["xiaohe", "ms2003", "ziranma", "sougou", "abc", "custom"] {
            value["shuangpin_scheme"] = id.into();
            let settings: Settings = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(settings.input_mode, InputMode::Shuangpin);
            assert_eq!(settings.shuangpin_scheme.name(), id);
            assert_eq!(SchemeId::from_name(id), Some(settings.shuangpin_scheme));
            assert_eq!(serde_json::to_value(settings).unwrap(), value);
        }
        value["shuangpin_scheme"] = "unsupported".into();
        assert!(serde_json::from_value::<Settings>(value).is_err());
    }

    #[test]
    fn paging_defaults_are_compatible_and_modifiers_are_not_bindable() {
        let mut value = serde_json::json!({"page_size":5,"vertical":false,"correct_gn":false,"fuzzy_retroflex":false});
        assert_eq!(
            serde_json::from_value::<Settings>(value.clone()).unwrap(),
            Settings::default()
        );
        value["fuzzy"] = serde_json::json!({"z_zh":true});
        value["page_brackets"] = true.into();
        let mut settings: Settings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            settings.fuzzy,
            FuzzyPairs {
                z_zh: true,
                ..Default::default()
            }
        );
        assert_eq!(
            settings.validate(),
            Err("方括号不能同时用于翻页和以词定字。")
        );
        settings.bracket_select = false;
        assert_eq!(settings.validate(), Ok(()));
        value["bracket_select"] = false.into();
        for modifier in ["ctrl", "alt", "ctrl_tab", "alt_next"] {
            let mut invalid = value.clone();
            invalid[modifier] = true.into();
            assert!(serde_json::from_value::<Settings>(invalid).is_err());
        }
    }

    #[test]
    fn old_settings_enable_chinese_marks_but_old_updates_do_not_claim_support() {
        let settings: Settings = serde_json::from_str(
            r#"{"page_size":5,"vertical":false,"correct_gn":false,"fuzzy_retroflex":false}"#,
        )
        .unwrap();
        assert!(settings.chinese_punctuation);
        assert!(!settings.full_width && !settings.auto_pair_punctuation);
        let response = decode_response(
            br#"{"op":"update","v":1,"id":2,"preedit":"","candidates":[],"commit":"a","consumed":true}"#,
        )
        .unwrap();
        assert!(matches!(
            response,
            Response::Update {
                chinese_punctuation: false,
                full_width: false,
                auto_pair_punctuation: false,
                commit_cursor_back: 0,
                ..
            }
        ));
    }

    #[test]
    fn frames_can_arrive_in_pieces() {
        let frame = encode_request(&Request::Reset { v: 1, id: 7 }).unwrap();
        let mut decoder = FrameDecoder::new();
        assert!(decoder.push(&frame[..3]).unwrap().is_empty());
        let frames = decoder.push(&frame[3..]).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(decode_request(&frames[0]).unwrap().id(), 7);
        assert_eq!(decoder.pending(), 0);
    }

    #[test]
    fn oversized_frame_is_rejected() {
        let mut decoder = FrameDecoder::new();
        let len = (MAX_FRAME_LEN as u32).saturating_add(1).to_le_bytes();
        let err = decoder.push(&len).unwrap_err();
        assert_eq!(
            err,
            ProtocolError::TooLarge(MAX_FRAME_LEN + 1, MAX_FRAME_LEN)
        );
    }

    #[test]
    fn handwritten_text_service_frames_decode() {
        let cases = [
            (
                br#"{"op":"ping","v":1,"id":1}"#.as_slice(),
                Request::Ping { v: 1, id: 1 },
            ),
            (
                br#"{"op":"reset","v":1,"id":2}"#.as_slice(),
                Request::Reset { v: 1, id: 2 },
            ),
            (
                br#"{"op":"deactivate","v":1,"id":3}"#.as_slice(),
                Request::Deactivate { v: 1, id: 3 },
            ),
            (
                br#"{"op":"key","v":1,"id":4,"key":{"kind":"char","ch":"a","shift":false,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 4,
                    key: KeyMessage {
                        kind: KeyKindMessage::Char { ch: 'a' },
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":5,"key":{"kind":"space","shift":true,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 5,
                    key: KeyMessage {
                        kind: KeyKindMessage::Space,
                        shift: true,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":12,"key":{"kind":"digit","n":3,"shift":false,"ctrl":true,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 12,
                    key: KeyMessage {
                        kind: KeyKindMessage::Digit { n: 3 },
                        shift: false,
                        ctrl: true,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":8,"key":{"kind":"backspace","shift":false,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 8,
                    key: KeyMessage {
                        kind: KeyKindMessage::Backspace,
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\"","shift":false,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 11,
                    key: KeyMessage {
                        kind: KeyKindMessage::Char { ch: '"' },
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\\","shift":false,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 11,
                    key: KeyMessage {
                        kind: KeyKindMessage::Char { ch: '\\' },
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
            (
                br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\n","shift":false,"ctrl":false,"alt":false}}"#
                    .as_slice(),
                Request::Key {
                    v: 1,
                    id: 11,
                    key: KeyMessage {
                        kind: KeyKindMessage::Char { ch: '\n' },
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            ),
        ];
        for (payload, expected) in cases {
            assert_eq!(decode_request(payload).unwrap(), expected);
        }
        let ni = "{\"op\":\"key\",\"v\":1,\"id\":11,\"key\":{\"kind\":\"char\",\"ch\":\"你\",\"shift\":false,\"ctrl\":false,\"alt\":false}}";
        match decode_request(ni.as_bytes()).unwrap() {
            Request::Key {
                key:
                    KeyMessage {
                        kind: KeyKindMessage::Char { ch: '你' },
                        ..
                    },
                ..
            } => {}
            other => panic!("unexpected request: {other:?}"),
        }

        let response = decode_response(
            br#"{"op":"update","v":1,"id":4,"preedit":"a","candidates":[],"commit":null,"consumed":true}"#,
        )
        .unwrap();
        assert!(matches!(
            response,
            Response::Update {
                id: 4,
                consumed: true,
                commit: None,
                ..
            }
        ));
    }
}
