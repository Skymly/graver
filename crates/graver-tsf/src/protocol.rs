//! Handwritten v1 frames for the in-process text service.
//!
//! This module must not depend on serde, graver-ipc, or Win32. The bytes it
//! emits are the golden request frames `graver-ipc` decodes. Responses are
//! parsed here so a protocol error can be turned into "return the key"
//! without panicking.

use std::fmt::Write as _;

pub const PROTOCOL_VERSION: u32 = 1;
/// Default prefix. Session::connect appends the current process user's SID.
pub const PIPE_NAME: &str = r"\\.\pipe\Graver";
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    Empty,
    TooLarge,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Char(char),
    Backspace,
    UndoLearning,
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
    Digit(u8),
    Choose(u8),
    Pin(u8),
    Unpin(u8),
    Forget(u8),
    Other,
}

impl KeyKind {
    pub(super) fn menu_action(self) -> bool {
        matches!(self, Self::Pin(_) | Self::Unpin(_) | Self::Forget(_))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CandidateActions {
    pub can_pin: bool,
    pub pinned: bool,
    pub learned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRequest {
    pub kind: KeyKind,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRequest {
    Ping { id: u64 },
    StartPinyin { id: u64 },
    Reset { id: u64 },
    Deactivate { id: u64 },
    Key { id: u64, key: KeyRequest },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionUpdate {
    pub id: u64,
    pub preedit: String,
    pub commit: Option<String>,
    pub commit_cursor_back: usize,
    pub consumed: bool,
    pub candidates: Vec<String>,
    pub actions: Vec<CandidateActions>,
    pub comments: Vec<String>,
    pub selected: usize,
    pub page: usize,
    pub pages: usize,
    pub cursor: usize,
    pub vertical: bool,
    pub chinese_punctuation: bool,
    pub full_width: bool,
    pub auto_pair_punctuation: bool,
    pub page_pgup_pgdn: bool,
    pub page_minus_equal: bool,
    pub page_comma_period: bool,
    pub page_brackets: bool,
    pub page_tab: bool,
    pub bracket_select: bool,
    pub second_third_semicolon_quote: bool,
    pub shuangpin: bool,
    pub shuangpin_scheme: &'static str,
    pub traditional: bool,
    pub can_undo_learning: bool,
    pub v_mode: bool,
    pub number_select: bool,
}

impl CompositionUpdate {
    pub(super) fn permits(&self, kind: KeyKind) -> bool {
        let (KeyKind::Pin(n) | KeyKind::Unpin(n) | KeyKind::Forget(n)) = kind else {
            return false;
        };
        if n == 0
            || self.preedit.is_empty()
            || self.v_mode
            || self.actions.len() != self.candidates.len()
        {
            return false;
        }
        let Some(row) = self.actions.get(usize::from(n - 1)) else {
            return false;
        };
        match kind {
            KeyKind::Pin(_) => row.can_pin,
            KeyKind::Unpin(_) => row.pinned,
            KeyKind::Forget(_) => row.learned,
            _ => false,
        }
    }
}

impl Default for CompositionUpdate {
    fn default() -> Self {
        Self {
            id: 0,
            preedit: String::new(),
            commit: None,
            commit_cursor_back: 0,
            consumed: false,
            candidates: Vec::new(),
            actions: Vec::new(),
            comments: Vec::new(),
            selected: 0,
            page: 0,
            pages: 0,
            cursor: 0,
            vertical: false,
            chinese_punctuation: false,
            full_width: false,
            auto_pair_punctuation: false,
            // Preserve the original v1 key map when a peer omits these flags.
            page_pgup_pgdn: true,
            page_minus_equal: true,
            page_comma_period: false,
            page_brackets: false,
            page_tab: false,
            bracket_select: true,
            second_third_semicolon_quote: false,
            shuangpin: false,
            shuangpin_scheme: "xiaohe",
            traditional: false,
            can_undo_learning: false,
            v_mode: false,
            number_select: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientResponse {
    Pong { id: u64 },
    Update(CompositionUpdate),
    Error { id: u64, message: String },
}

pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.is_empty() {
        return Err(ProtocolError::Empty);
    }
    if payload.len() > MAX_FRAME_LEN {
        return Err(ProtocolError::TooLarge);
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn encode_request_json(request: &ClientRequest) -> Vec<u8> {
    let json = match *request {
        ClientRequest::Ping { id } => format!(r#"{{"op":"ping","v":1,"id":{id}}}"#),
        ClientRequest::StartPinyin { id } => format!(r#"{{"op":"start_pinyin","v":1,"id":{id}}}"#),
        ClientRequest::Reset { id } => format!(r#"{{"op":"reset","v":1,"id":{id}}}"#),
        ClientRequest::Deactivate { id } => format!(r#"{{"op":"deactivate","v":1,"id":{id}}}"#),
        ClientRequest::Key { id, key } => encode_key_json(id, &key),
    };
    json.into_bytes()
}

pub fn encode_request_frame(request: &ClientRequest) -> Result<Vec<u8>, ProtocolError> {
    encode_frame(&encode_request_json(request))
}

pub fn parse_response(payload: &[u8]) -> Result<ClientResponse, ProtocolError> {
    let text = std::str::from_utf8(payload).map_err(|_| ProtocolError::Invalid)?;
    let value = Parser::parse(text)?;
    let op = value.field("op")?.as_str()?;
    let version = value.field("v")?.as_u64()?;
    if version != u64::from(PROTOCOL_VERSION) {
        return Err(ProtocolError::Invalid);
    }
    let id = value.field("id")?.as_u64()?;
    match op {
        "pong" => Ok(ClientResponse::Pong { id }),
        "error" => Ok(ClientResponse::Error {
            id,
            message: value.field("message")?.as_str()?.to_owned(),
        }),
        "update" => {
            let items = value.field("candidates")?.as_array()?;
            if items.len() > 9 {
                return Err(ProtocolError::Invalid);
            }
            let candidates = items
                .iter()
                .map(|item| {
                    let text = item.field("text")?.as_str()?;
                    if text.is_empty()
                        || text.encode_utf16().count() > 512
                        || text.chars().any(char::is_control)
                    {
                        return Err(ProtocolError::Invalid);
                    }
                    Ok(text.to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let actions = items
                .iter()
                .map(|item| {
                    let flags = CandidateActions {
                        can_pin: item.bool_or("can_pin", false)?,
                        pinned: item.bool_or("pinned", false)?,
                        learned: item.bool_or("learned", false)?,
                    };
                    if flags.can_pin && flags.pinned {
                        return Err(ProtocolError::Invalid);
                    }
                    Ok(flags)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let comments = items
                .iter()
                .map(|item| {
                    let comment = item.field("comment").map_or(Ok(""), Json::as_str)?;
                    if comment.len() > 256 || comment.chars().any(char::is_control) {
                        return Err(ProtocolError::Invalid);
                    }
                    Ok(comment.to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let preedit = value.field("preedit")?.as_str()?.to_owned();
            let length = preedit.encode_utf16().count();
            let cursor = value.number_or("cursor", length)?;
            let selected = value.number_or("selected", 0)?;
            let page = value.number_or("page", 0)?;
            let pages = value.number_or("pages", usize::from(!items.is_empty()))?;
            if length > 512
                || cursor > length
                || selected >= items.len().max(1)
                || page >= pages.max(1)
                || pages > 1000
                || (items.is_empty() != (pages == 0))
                || preedit
                    .encode_utf16()
                    .nth(cursor)
                    .is_some_and(|u| (0xdc00..=0xdfff).contains(&u))
            {
                return Err(ProtocolError::Invalid);
            }
            let commit = match value.field("commit")? {
                Json::Null => None,
                other => Some(other.as_str()?.to_owned()),
            };
            let consumed = value.field("consumed")?.as_bool()?;
            let can_undo_learning = value.bool_or("can_undo_learning", false)?;
            if can_undo_learning && (!consumed || commit.as_deref().is_none_or(str::is_empty)) {
                return Err(ProtocolError::Invalid);
            }
            let commit_cursor_back = value.number_or("commit_cursor_back", 0)?;
            if preedit.chars().any(char::is_control)
                || commit.as_deref().is_some_and(|s| {
                    !preedit.is_empty()
                        || s.encode_utf16().count() > 512
                        || s.chars().any(char::is_control)
                })
            {
                return Err(ProtocolError::Invalid);
            }
            if commit_cursor_back != 0 {
                let text = commit.as_deref().ok_or(ProtocolError::Invalid)?;
                let len = text.encode_utf16().count();
                if !consumed
                    || commit_cursor_back > len
                    || text
                        .encode_utf16()
                        .nth(len - commit_cursor_back)
                        .is_some_and(|unit| (0xdc00..=0xdfff).contains(&unit))
                {
                    return Err(ProtocolError::Invalid);
                }
            }
            let defaults = CompositionUpdate::default();
            let page_brackets = value.bool_or("page_brackets", defaults.page_brackets)?;
            let bracket_select = value.bool_or("bracket_select", defaults.bracket_select)?;
            if page_brackets && bracket_select {
                return Err(ProtocolError::Invalid);
            }
            let shuangpin = match value
                .field("input_mode")
                .map_or(Ok("full_pinyin"), Json::as_str)?
            {
                "full_pinyin" => false,
                "shuangpin" => true,
                _ => return Err(ProtocolError::Invalid),
            };
            let scheme = value
                .field("shuangpin_scheme")
                .map_or(Ok("xiaohe"), Json::as_str)?;
            let shuangpin_scheme = ["xiaohe", "ms2003", "ziranma", "sougou", "abc", "custom"]
                .into_iter()
                .find(|name| *name == scheme)
                .ok_or(ProtocolError::Invalid)?;
            let v_mode = value.bool_or("v_mode", false)?;
            let number_select = value.bool_or("number_select", false)?;
            if (v_mode && (shuangpin || !preedit.starts_with('v')))
                || (number_select && (!v_mode || candidates.is_empty()))
            {
                return Err(ProtocolError::Invalid);
            }
            Ok(ClientResponse::Update(CompositionUpdate {
                v_mode,
                number_select,
                shuangpin,
                shuangpin_scheme,
                traditional: value.bool_or("traditional", false)?,
                can_undo_learning,
                id,
                preedit,
                cursor,
                vertical: value.bool_or("vertical", false)?,
                chinese_punctuation: value.bool_or("chinese_punctuation", false)?,
                full_width: value.bool_or("full_width", false)?,
                auto_pair_punctuation: value.bool_or("auto_pair_punctuation", false)?,
                page_pgup_pgdn: value.bool_or("page_pgup_pgdn", defaults.page_pgup_pgdn)?,
                page_minus_equal: value.bool_or("page_minus_equal", defaults.page_minus_equal)?,
                page_comma_period: value
                    .bool_or("page_comma_period", defaults.page_comma_period)?,
                page_brackets,
                page_tab: value.bool_or("page_tab", defaults.page_tab)?,
                bracket_select,
                second_third_semicolon_quote: value.bool_or(
                    "second_third_semicolon_quote",
                    defaults.second_third_semicolon_quote,
                )?,
                selected,
                page,
                pages,
                candidates,
                actions,
                comments,
                commit,
                commit_cursor_back,
                consumed,
            }))
        }
        _ => Err(ProtocolError::Invalid),
    }
}

fn encode_key_json(id: u64, key: &KeyRequest) -> String {
    let mut out = format!(r#"{{"op":"key","v":1,"id":{id},"key":{{"kind":"#);
    match key.kind {
        KeyKind::Char(ch) => {
            out.push_str(r#""char","ch":"#);
            push_json_string(&mut out, &ch.to_string());
        }
        KeyKind::Backspace => out.push_str(r#""backspace""#),
        KeyKind::UndoLearning => out.push_str(r#""undo_learning""#),
        KeyKind::Escape => out.push_str(r#""escape""#),
        KeyKind::Space => out.push_str(r#""space""#),
        KeyKind::Enter => out.push_str(r#""enter""#),
        KeyKind::Left => out.push_str(r#""left""#),
        KeyKind::Right => out.push_str(r#""right""#),
        KeyKind::Up => out.push_str(r#""up""#),
        KeyKind::Down => out.push_str(r#""down""#),
        KeyKind::PageUp => out.push_str(r#""page_up""#),
        KeyKind::PageDown => out.push_str(r#""page_down""#),
        KeyKind::PanelPageUp => out.push_str(r#""panel_page_up""#),
        KeyKind::PanelPageDown => out.push_str(r#""panel_page_down""#),
        KeyKind::Tab => out.push_str(r#""tab""#),
        KeyKind::Delete => out.push_str(r#""delete""#),
        KeyKind::Pin(n) | KeyKind::Unpin(n) | KeyKind::Forget(n) => {
            let kind = match key.kind {
                KeyKind::Pin(_) => "pin",
                KeyKind::Unpin(_) => "unpin",
                _ => "forget",
            };
            let _ = write!(out, r#""{kind}","n":{n}"#);
        }
        KeyKind::Digit(n) | KeyKind::Choose(n) => {
            if matches!(key.kind, KeyKind::Choose(_)) {
                out.push_str(r#""choose","n":"#);
            } else {
                out.push_str(r#""digit","n":"#);
            }
            let _ = write!(out, "{n}");
        }
        KeyKind::Other => out.push_str(r#""other""#),
    }
    out.push_str(r#","shift":"#);
    out.push_str(bool_json(key.shift));
    out.push_str(r#","ctrl":"#);
    out.push_str(bool_json(key.ctrl));
    out.push_str(r#","alt":"#);
    out.push_str(bool_json(key.alt));
    out.push_str("}}");
    out
}

fn bool_json(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn bool_or(&self, name: &str, default: bool) -> Result<bool, ProtocolError> {
        self.field(name).map_or(Ok(default), Json::as_bool)
    }

    fn number_or(&self, name: &str, default: usize) -> Result<usize, ProtocolError> {
        match self.field(name) {
            Ok(v) => usize::try_from(v.as_u64()?).map_err(|_| ProtocolError::Invalid),
            Err(_) => Ok(default),
        }
    }

    fn field(&self, name: &str) -> Result<&Json, ProtocolError> {
        match self {
            Self::Object(fields) => fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
                .ok_or(ProtocolError::Invalid),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn as_str(&self) -> Result<&str, ProtocolError> {
        match self {
            Self::String(value) => Ok(value),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn as_bool(&self) -> Result<bool, ProtocolError> {
        match self {
            Self::Bool(value) => Ok(*value),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn as_u64(&self) -> Result<u64, ProtocolError> {
        match self {
            Self::Number(value) => Ok(*value),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn as_array(&self) -> Result<&[Json], ProtocolError> {
        match self {
            Self::Array(value) => Ok(value),
            _ => Err(ProtocolError::Invalid),
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    i: usize,
}

impl<'a> Parser<'a> {
    fn parse(text: &'a str) -> Result<Json, ProtocolError> {
        let mut parser = Self { text, i: 0 };
        parser.skip();
        let value = parser.value(0)?;
        parser.skip();
        if parser.i != parser.text.len() {
            return Err(ProtocolError::Invalid);
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Json, ProtocolError> {
        if depth > 8 {
            return Err(ProtocolError::Invalid);
        }
        self.skip();
        let next = self.peek().ok_or(ProtocolError::Invalid)?;
        match next {
            'n' => self.keyword("null").map(|()| Json::Null),
            't' => self.keyword("true").map(|()| Json::Bool(true)),
            'f' => self.keyword("false").map(|()| Json::Bool(false)),
            '"' => Ok(Json::String(self.string()?)),
            '[' => self.array(depth),
            '{' => self.object(depth),
            '0'..='9' => Ok(Json::Number(self.number()?)),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, ProtocolError> {
        self.expect('{')?;
        let mut fields = Vec::new();
        self.skip();
        if self.peek() == Some('}') {
            self.i += 1;
            return Ok(Json::Object(fields));
        }
        loop {
            self.skip();
            let key = self.string()?;
            self.skip();
            self.expect(':')?;
            let value = self.value(depth + 1)?;
            if fields.len() >= 32 || fields.iter().any(|(name, _)| *name == key) {
                return Err(ProtocolError::Invalid);
            }
            fields.push((key, value));
            self.skip();
            match self.peek() {
                Some(',') => self.i += 1,
                Some('}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(ProtocolError::Invalid),
            }
        }
        Ok(Json::Object(fields))
    }

    fn array(&mut self, depth: usize) -> Result<Json, ProtocolError> {
        self.expect('[')?;
        let mut items = Vec::new();
        self.skip();
        if self.peek() == Some(']') {
            self.i += 1;
            return Ok(Json::Array(items));
        }
        loop {
            if items.len() == 9 {
                return Err(ProtocolError::Invalid);
            }
            items.push(self.value(depth + 1)?);
            self.skip();
            match self.peek() {
                Some(',') => self.i += 1,
                Some(']') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(ProtocolError::Invalid),
            }
        }
        Ok(Json::Array(items))
    }

    fn string(&mut self) -> Result<String, ProtocolError> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            let ch = self.bump().ok_or(ProtocolError::Invalid)?;
            match ch {
                '"' => return Ok(out),
                '\\' => out.push(self.escape()?),
                ch if (ch as u32) < 0x20 => return Err(ProtocolError::Invalid),
                ch => out.push(ch),
            }
        }
    }

    fn escape(&mut self) -> Result<char, ProtocolError> {
        match self.bump().ok_or(ProtocolError::Invalid)? {
            '"' => Ok('"'),
            '\\' => Ok('\\'),
            '/' => Ok('/'),
            'b' => Ok('\u{0008}'),
            'f' => Ok('\u{000c}'),
            'n' => Ok('\n'),
            'r' => Ok('\r'),
            't' => Ok('\t'),
            'u' => self.unicode_escape(),
            _ => Err(ProtocolError::Invalid),
        }
    }

    fn unicode_escape(&mut self) -> Result<char, ProtocolError> {
        let unit = self.hex4()?;
        if (0xD800..=0xDBFF).contains(&unit) {
            if self.bump() != Some('\\') || self.bump() != Some('u') {
                return Err(ProtocolError::Invalid);
            }
            let low = self.hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(ProtocolError::Invalid);
            }
            let cp = 0x10000 + (((unit - 0xD800) << 10) | (low - 0xDC00));
            char::from_u32(cp).ok_or(ProtocolError::Invalid)
        } else {
            char::from_u32(unit).ok_or(ProtocolError::Invalid)
        }
    }

    fn hex4(&mut self) -> Result<u32, ProtocolError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let ch = self.bump().ok_or(ProtocolError::Invalid)?;
            let digit = ch.to_digit(16).ok_or(ProtocolError::Invalid)?;
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn number(&mut self) -> Result<u64, ProtocolError> {
        let start = self.i;
        while matches!(self.peek(), Some('0'..='9')) {
            self.i += 1;
        }
        if self.i == start || (self.i > start + 1 && self.text.as_bytes()[start] == b'0') {
            return Err(ProtocolError::Invalid);
        }
        self.text[start..self.i]
            .parse()
            .map_err(|_| ProtocolError::Invalid)
    }

    fn keyword(&mut self, expected: &str) -> Result<(), ProtocolError> {
        let end = self.i + expected.len();
        if self.text.get(self.i..end) != Some(expected) {
            return Err(ProtocolError::Invalid);
        }
        self.i = end;
        Ok(())
    }

    fn expect(&mut self, expected: char) -> Result<(), ProtocolError> {
        if self.bump() == Some(expected) {
            Ok(())
        } else {
            Err(ProtocolError::Invalid)
        }
    }

    fn skip(&mut self) {
        while matches!(self.peek(), Some(' ' | '\n' | '\r' | '\t')) {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.text[self.i..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.i += ch.len_utf8();
        Some(ch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: u64, kind: KeyKind, shift: bool, ctrl: bool, alt: bool) -> ClientRequest {
        ClientRequest::Key {
            id,
            key: KeyRequest {
                kind,
                shift,
                ctrl,
                alt,
            },
        }
    }

    #[test]
    fn pipe_name_and_limits_stay_fixed() {
        assert_eq!(PIPE_NAME, r"\\.\pipe\Graver");
        assert_eq!(PROTOCOL_VERSION, 1);
        assert_eq!(MAX_FRAME_LEN, 1024 * 1024);
    }

    #[test]
    fn golden_requests_match_the_service_wire_format() {
        assert_eq!(
            encode_request_json(&ClientRequest::Ping { id: 1 }),
            br#"{"op":"ping","v":1,"id":1}"#
        );
        assert_eq!(
            encode_request_json(&ClientRequest::Reset { id: 2 }),
            br#"{"op":"reset","v":1,"id":2}"#
        );
        assert_eq!(
            encode_request_json(&ClientRequest::Deactivate { id: 3 }),
            br#"{"op":"deactivate","v":1,"id":3}"#
        );
        assert_eq!(
            encode_request_json(&key(4, KeyKind::Char('a'), false, false, false)),
            br#"{"op":"key","v":1,"id":4,"key":{"kind":"char","ch":"a","shift":false,"ctrl":false,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(5, KeyKind::Space, true, false, false)),
            br#"{"op":"key","v":1,"id":5,"key":{"kind":"space","shift":true,"ctrl":false,"alt":false}}"#
        );
        for (kind, name, shift) in [
            (KeyKind::PageUp, "page_up", false),
            (KeyKind::PageDown, "page_down", false),
            (KeyKind::PanelPageUp, "panel_page_up", false),
            (KeyKind::PanelPageDown, "panel_page_down", false),
            (KeyKind::Tab, "tab", false),
            (KeyKind::Tab, "tab", true),
        ] {
            let expected = format!(
                r#"{{"op":"key","v":1,"id":6,"key":{{"kind":"{name}","shift":{shift},"ctrl":false,"alt":false}}}}"#
            );
            assert_eq!(
                encode_request_json(&key(6, kind, shift, false, false)),
                expected.as_bytes()
            );
        }
        assert_eq!(
            encode_request_json(&key(12, KeyKind::Digit(3), false, true, false)),
            br#"{"op":"key","v":1,"id":12,"key":{"kind":"digit","n":3,"shift":false,"ctrl":true,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(8, KeyKind::Backspace, false, false, false)),
            br#"{"op":"key","v":1,"id":8,"key":{"kind":"backspace","shift":false,"ctrl":false,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(11, KeyKind::Char('"'), false, false, false)),
            br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\"","shift":false,"ctrl":false,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(11, KeyKind::Char('\\'), false, false, false)),
            br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\\","shift":false,"ctrl":false,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(11, KeyKind::Char('\n'), false, false, false)),
            br#"{"op":"key","v":1,"id":11,"key":{"kind":"char","ch":"\n","shift":false,"ctrl":false,"alt":false}}"#
        );
        assert_eq!(
            encode_request_json(&key(11, KeyKind::Char('你'), false, false, false)),
            "{\"op\":\"key\",\"v\":1,\"id\":11,\"key\":{\"kind\":\"char\",\"ch\":\"你\",\"shift\":false,\"ctrl\":false,\"alt\":false}}".as_bytes()
        );
    }

    #[test]
    fn golden_responses_preserve_candidates() {
        assert_eq!(
            parse_response(br#"{"op":"pong","v":1,"id":1}"#).unwrap(),
            ClientResponse::Pong { id: 1 }
        );
        assert_eq!(
            parse_response(
                br#"{"op":"update","v":1,"id":4,"preedit":"a","candidates":[],"commit":null,"consumed":true}"#
            )
            .unwrap(),
            ClientResponse::Update(CompositionUpdate {
                id: 4,
                preedit: "a".into(),
                commit: None,
                consumed: true,
                cursor: 1,
                page_pgup_pgdn: true,
                page_minus_equal: true,
                page_comma_period: false,
                page_brackets: false,
                page_tab: false,
                bracket_select: true,
                second_third_semicolon_quote: false,
                ..Default::default()
            })
        );
        assert_eq!(
            parse_response(
                br#"{"op":"update","v":1,"id":9,"preedit":"","candidates":[{"text":"ni"}],"commit":"ni","consumed":true}"#
            )
            .unwrap(),
            ClientResponse::Update(CompositionUpdate {
                id: 9,
                preedit: String::new(),
                commit: Some("ni".into()),
                consumed: true,
                candidates: vec!["ni".into()],
                actions: vec![CandidateActions::default()],
                comments: vec![String::new()],
                pages: 1,
                ..Default::default()
            })
        );
        assert_eq!(
            parse_response(
                br#"{"op":"error","v":1,"id":6,"message":"unsupported protocol version 99"}"#
            )
            .unwrap(),
            ClientResponse::Error {
                id: 6,
                message: "unsupported protocol version 99".into(),
            }
        );
    }

    #[test]
    fn menu_rows_require_typed_metadata_and_never_send_display_text() {
        let frame = |extra: &str| {
            format!(
                r#"{{"op":"update","v":1,"id":1,"preedit":"shi","candidates":[{{"text":"時"{extra}}}],"commit":null,"consumed":true}}"#
            )
        };
        let ClientResponse::Update(legacy) = parse_response(frame("").as_bytes()).unwrap() else {
            panic!()
        };
        assert_eq!(legacy.actions, [CandidateActions::default()]);
        for invalid in [r#", "learned":42"#, r#", "pinned":true,"can_pin":true"#] {
            assert_eq!(
                parse_response(frame(invalid).as_bytes()),
                Err(ProtocolError::Invalid)
            );
        }
        for (kind, tag) in [
            (KeyKind::Pin(2), "pin"),
            (KeyKind::Unpin(2), "unpin"),
            (KeyKind::Forget(2), "forget"),
        ] {
            let encoded = encode_key_json(
                4,
                &KeyRequest {
                    kind,
                    shift: false,
                    ctrl: false,
                    alt: false,
                },
            );
            assert!(encoded.contains(&format!(r#""kind":"{tag}","n":2"#)));
            assert!(!encoded.contains('時'));
        }
    }

    #[test]
    fn v_mode_select_is_distinct_from_continuing_a_number() {
        let key = KeyRequest {
            kind: KeyKind::Choose(2),
            shift: false,
            ctrl: false,
            alt: false,
        };
        assert!(encode_key_json(7, &key).contains(r#""kind":"choose","n":2"#));
        let update = r#"{"op":"update","v":1,"id":5,"preedit":"v1","candidates":[{"text":"、"}],"v_mode":true,"number_select":true,"commit":null,"consumed":true}"#;
        assert!(matches!(
            parse_response(update.as_bytes()),
            Ok(ClientResponse::Update(CompositionUpdate {
                v_mode: true,
                number_select: true,
                ..
            }))
        ));
        assert_eq!(
            parse_response(
                update
                    .replace("\"v_mode\":true", "\"v_mode\":false")
                    .as_bytes()
            ),
            Err(ProtocolError::Invalid)
        );
    }

    #[test]
    fn learning_undo_is_opt_in_for_committed_updates_only() {
        let frame = |commit: &str| {
            format!(
                r#"{{"op":"update","v":1,"id":3,"preedit":"","candidates":[],"commit":{commit},"consumed":true,"traditional":true,"can_undo_learning":true}}"#
            )
        };
        assert!(matches!(
            parse_response(frame(r#""中國""#).as_bytes()),
            Ok(ClientResponse::Update(CompositionUpdate {
                traditional: true,
                can_undo_learning: true,
                ..
            }))
        ));
        for commit in ["null", r#""""#] {
            assert_eq!(
                parse_response(frame(commit).as_bytes()),
                Err(ProtocolError::Invalid)
            );
        }
    }

    #[test]
    fn double_pinyin_modes_and_semicolon_are_lossless() {
        let frame = |mode: &str, scheme: &str| {
            format!(
                r#"{{"op":"update","v":1,"id":1,"preedit":"bzj;","candidates":[{{"text":"北京"}}],"commit":null,"consumed":true,"input_mode":"{mode}","shuangpin_scheme":"{scheme}"}}"#
            )
        };
        assert!(
            matches!(parse_response(frame("shuangpin","ms2003").as_bytes()).unwrap(),
            ClientResponse::Update(CompositionUpdate {shuangpin:true,shuangpin_scheme:"ms2003",preedit,..}) if preedit=="bzj;")
        );
        for (mode, scheme) in [("shuangpin", "bad"), ("illegal", "xiaohe")] {
            assert_eq!(
                parse_response(frame(mode, scheme).as_bytes()),
                Err(ProtocolError::Invalid)
            );
        }
    }

    #[test]
    fn key_bindings_reject_non_boolean_values() {
        let ambiguous = br#"{"op":"update","v":1,"id":1,"preedit":"","candidates":[],"commit":null,"consumed":false,"page_brackets":true}"#;
        assert_eq!(parse_response(ambiguous), Err(ProtocolError::Invalid));
        for name in [
            "page_pgup_pgdn",
            "page_minus_equal",
            "page_comma_period",
            "page_brackets",
            "page_tab",
            "bracket_select",
            "second_third_semicolon_quote",
        ] {
            let json = format!(
                r#"{{"op":"update","v":1,"id":1,"preedit":"","candidates":[],"commit":null,"consumed":false,"{name}":1}}"#
            );
            assert_eq!(
                parse_response(json.as_bytes()),
                Err(ProtocolError::Invalid),
                "{name}"
            );
        }
    }

    #[test]
    fn protocol_limits_are_in_utf16_units_not_utf8_bytes() {
        let preedit = "你".repeat(512);
        let frame = |text: &str| {
            format!(
                r#"{{"op":"update","v":1,"id":2,"preedit":"{preedit}","candidates":[{{"text":"{text}"}}],"commit":null,"consumed":true}}"#
            )
        };
        assert!(parse_response(frame(&preedit).as_bytes()).is_ok());
        assert_eq!(
            parse_response(frame(&"𠀀".repeat(257)).as_bytes()),
            Err(ProtocolError::Invalid)
        );
        let commit = format!(
            r#"{{"op":"update","v":1,"id":3,"preedit":"","candidates":[],"commit":"{preedit}x","consumed":true}}"#
        );
        assert_eq!(
            parse_response(commit.as_bytes()),
            Err(ProtocolError::Invalid)
        );
    }

    #[test]
    fn paired_commit_cannot_move_outside_its_own_utf16_text() {
        let frame = |commit: &str, back: &str, consumed: bool| {
            let json = format!(
                r#"{{"op":"update","v":1,"id":2,"preedit":"","candidates":[],"commit":{commit},"consumed":{consumed},"chinese_punctuation":true,"auto_pair_punctuation":true,"commit_cursor_back":{back}}}"#
            );
            parse_response(json.as_bytes())
        };
        assert!(matches!(
            frame(r#""（𠀀）""#, "1", true).unwrap(),
            ClientResponse::Update(CompositionUpdate {
                chinese_punctuation: true,
                full_width: false,
                auto_pair_punctuation: true,
                commit_cursor_back: 1,
                ..
            })
        ));
        for (text, back, consumed) in [
            ("null", "1", true),
            (r#""()""#, "3", true),
            (r#""（𠀀）""#, "2", true),
            (r#""()""#, "1", false),
            (r#""()""#, "4294967297", true),
            (r#""()""#, "false", true),
        ] {
            assert_eq!(frame(text, back, consumed), Err(ProtocolError::Invalid));
        }
    }

    #[test]
    fn invalid_payloads_fail_instead_of_panicking() {
        assert_eq!(parse_response(b"").unwrap_err(), ProtocolError::Invalid);
        assert_eq!(parse_response(b"{").unwrap_err(), ProtocolError::Invalid);
        assert_eq!(
            parse_response(br#"{"op":"update","v":2,"id":1}"#).unwrap_err(),
            ProtocolError::Invalid
        );
        assert_eq!(encode_frame(b"").unwrap_err(), ProtocolError::Empty);
        let frame = encode_request_frame(&ClientRequest::Ping { id: 1 }).unwrap();
        assert_eq!(
            u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize,
            frame.len() - 4
        );
    }
}
