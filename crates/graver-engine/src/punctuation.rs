use crate::KeyKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Punctuation {
    pub chinese_punctuation: bool,
    pub full_width: bool,
    pub auto_pair_punctuation: bool,
}

impl Default for Punctuation {
    fn default() -> Self {
        Self {
            chinese_punctuation: true,
            full_width: false,
            auto_pair_punctuation: false,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct State {
    options: Punctuation,
    double_open: bool,
    single_open: bool,
    pub(super) after_digit: bool,
}

impl State {
    pub(super) fn configure(&mut self, options: Punctuation) {
        if self.options != options {
            self.options = options;
            self.reset();
        }
    }

    pub(super) fn reset(&mut self) {
        self.double_open = false;
        self.single_open = false;
        self.after_digit = false;
    }

    pub(super) fn idle(&mut self, kind: KeyKind) -> Option<(String, usize)> {
        let after_digit = std::mem::take(&mut self.after_digit);
        let ch = match kind {
            KeyKind::Char(ch) => ch,
            KeyKind::Digit(n @ 0..=9) => char::from(b'0' + n),
            KeyKind::Space => ' ',
            _ => return None,
        };
        if !self.options.full_width {
            self.after_digit = ch.is_ascii_digit();
            if after_digit && self.options.chinese_punctuation && matches!(ch, '.' | ':') {
                return Some((ch.into(), 0));
            }
        }
        self.translate(ch)
    }

    pub(super) fn translate(&mut self, ch: char) -> Option<(String, usize)> {
        let wide = self.options.full_width;
        if !wide && !self.options.chinese_punctuation {
            return None;
        }
        if self.options.auto_pair_punctuation {
            let pair = match ch {
                '(' => Some("（）"),
                '[' if wide => Some("［］"),
                '[' => Some("【】"),
                '{' if wide => Some("｛｝"),
                '<' if wide => Some("＜＞"),
                '<' | '《' => Some("《》"),
                '"' if wide => Some("＂＂"),
                '"' => Some("“”"),
                '\'' if wide => Some("＇＇"),
                '\'' => Some("‘’"),
                _ => None,
            };
            if let Some(pair) = pair {
                // Every closing mark above occupies one UTF-16 unit.
                return Some((pair.into(), 1));
            }
        }
        if wide && ch.is_ascii() {
            let full = match ch {
                ' ' => '\u{3000}',
                '!'..='~' => char::from_u32(u32::from(ch) + 0xfee0)?,
                _ => return None,
            };
            return Some((full.into(), 0));
        }

        let mark = match ch {
            ',' => "，",
            '.' => "。",
            '?' => "？",
            '!' => "！",
            ':' => "：",
            ';' => "；",
            '"' => {
                self.double_open = !self.double_open;
                if self.double_open { "“" } else { "”" }
            }
            '\'' => {
                self.single_open = !self.single_open;
                if self.single_open { "‘" } else { "’" }
            }
            '(' => "（",
            ')' => "）",
            '[' => "【",
            ']' => "】",
            '<' | '《' => "《",
            '>' | '》' => "》",
            '\\' => "、",
            '^' => "……",
            '_' => "——",
            '~' => "～",
            '$' => "￥",
            _ => return None,
        };
        Some((mark.into(), 0))
    }
}
