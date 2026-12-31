//! Offline candidates for the text following the full-pinyin `v` prefix.

mod calculator;
#[cfg(test)]
mod tests;

pub const MAX_PAYLOAD: usize = 128;

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
const FINANCIAL: [char; 10] = ['零', '壹', '贰', '叁', '肆', '伍', '陆', '柒', '捌', '玖'];
const SECTIONS: [&str; 4] = ["", "万", "亿", "万亿"];

// Each character is a selectable symbol. The seventh group is box drawing,
// not tab or other control characters.
const SYMBOLS: [&str; 9] = [
    "、，。；：？！…·“”‘’（）【】《》〈〉「」『』〔〕～",
    "①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳⑴⑵⑶⑷⑸⑹⑺⑻⑼⑽",
    "±×÷＝≠≈≤≥∞∑∏√∫∂∈∉∩∪⊂⊆∧∨∴∵∝∠⊥∥‰‱",
    "℃℉㎜㎝㎞㎡㎥㎏㎎㏄㎖ℓ㎐㎑㎒㎓㎅㎆㎇㎾㎍㎳㎧",
    "αβγδεζηθικλμνξοπρστυφχψωΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩ",
    "→←↑↓↗↘↙↖↔↕⇒⇐⇑⇓⇔⇕⇄⇆⇅↩↪↵",
    "─│┌┐└┘├┤┬┴┼━┃┏┓┗┛┣┫┳┻╋═║╔╗╚╝╠╣╦╩╬",
    "○●△▲▽▼◇◆□■◎◊◐◑◒◓◢◣◤◥◁◀▷▶",
    "※☆★§№©®™℡¶†‡‖¤￥€£¥¢♪♫",
];

/// Return candidates in display order. Invalid and incomplete inputs have none.
pub fn candidates(payload: &str) -> Vec<String> {
    if payload.is_empty() || payload.len() > MAX_PAYLOAD || !payload.is_ascii() {
        return Vec::new();
    }
    if let [digit @ b'1'..=b'9'] = payload.as_bytes() {
        let n = usize::from(digit - b'0');
        return SYMBOLS[n - 1]
            .chars()
            .chain([DIGITS[n], FINANCIAL[n]])
            .map(|ch| ch.to_string())
            .collect();
    }

    let result = if payload.contains(':') {
        time(payload)
    } else if let Some(separator @ (b'.' | b'-')) = payload.as_bytes().get(4).copied()
        && payload[..4].bytes().all(|ch| ch.is_ascii_digit())
        && payload.as_bytes()[5..].contains(&separator)
        && payload[5..]
            .bytes()
            .all(|ch| ch.is_ascii_digit() || ch == separator)
    {
        // Reserve date-shaped input even when it would also be valid subtraction.
        date(payload, char::from(separator))
    } else if payload.bytes().all(|ch| ch.is_ascii_digit() || ch == b'.') {
        number(payload)
    } else {
        calculator::evaluate(payload).map(|value| {
            let equation = format!("{payload}={value}");
            vec![value, equation]
        })
    };
    result.unwrap_or_default()
}

// Read each group of four digits independently. Missing groups and leading
// zeroes in the following group together produce just one connecting 零.
fn numeral(digits: &str, financial: bool) -> String {
    let (names, places) = if financial {
        (FINANCIAL, ["", "拾", "佰", "仟"])
    } else {
        (DIGITS, ["", "十", "百", "千"])
    };
    let mut text = String::new();
    let mut gap = false;
    for (scale, group) in digits.as_bytes().rchunks(4).enumerate().rev() {
        if group.iter().all(|&digit| digit == b'0') {
            gap = true;
            continue;
        }
        for (i, &digit) in group.iter().enumerate() {
            if digit == b'0' {
                gap = true;
                continue;
            }
            if gap && !text.is_empty() {
                text.push('零');
            }
            gap = false;
            let place = group.len() - i - 1;
            if financial || !text.is_empty() || digit != b'1' || place != 1 {
                text.push(names[usize::from(digit - b'0')]);
            }
            text.push_str(places[place]);
        }
        text.push_str(SECTIONS[scale]);
        gap = false;
    }
    if text.is_empty() {
        text.push('零');
    }
    text
}

fn number(payload: &str) -> Option<Vec<String>> {
    let (whole, fraction) = match payload.split_once('.') {
        Some((whole, fraction))
            if (1..=2).contains(&fraction.len())
                && fraction.bytes().all(|ch| ch.is_ascii_digit()) =>
        {
            (whole, fraction)
        }
        Some(_) => return None,
        None => (payload, ""),
    };
    if whole.is_empty() {
        return None;
    }
    let whole = whole.trim_start_matches('0');
    if whole.len() > 4 * SECTIONS.len() {
        return None;
    }
    let upper = numeral(whole, true);
    let mut amount = format!("{upper}元");
    let mut cents = fraction.bytes().map(|d| usize::from(d - b'0'));
    let jiao = cents.next().unwrap_or(0);
    let fen = cents.next().unwrap_or(0);
    if jiao == 0 && fen == 0 {
        amount.push('整');
    } else {
        amount.push(FINANCIAL[jiao]);
        if jiao != 0 {
            amount.push('角');
        }
        if fen != 0 {
            amount.push(FINANCIAL[fen]);
            amount.push('分');
        }
    }
    let mut result = Vec::new();
    if fraction.is_empty() {
        result.push(numeral(whole, false));
        if !whole.is_empty() {
            result.push(upper);
        }
    }
    result.push(format!("人民币{amount}"));
    result.push(amount);
    Some(result)
}

fn date(payload: &str, separator: char) -> Option<Vec<String>> {
    let mut fields = payload.split(separator);
    let (year, month, day) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() || month.len() > 2 || day.len() > 2 {
        return None;
    }
    let y = year.parse::<u16>().ok()?;
    let m = month.parse::<u8>().ok()?;
    let d = day.parse::<u8>().ok()?;
    let leap = y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let last = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if y == 0 || !(1..=last).contains(&d) {
        return None;
    }
    let chinese_year: String = year
        .bytes()
        .map(|ch| match ch {
            b'0' => '〇',
            _ => DIGITS[usize::from(ch - b'0')],
        })
        .collect();
    Some(vec![
        format!("{year}年{m}月{d}日"),
        format!(
            "{chinese_year}年{}月{}日",
            numeral(month, false),
            numeral(day, false)
        ),
    ])
}

fn time(payload: &str) -> Option<Vec<String>> {
    let mut arabic = String::new();
    let mut chinese = String::new();
    let mut fields = payload.split(':');
    for (unit, max) in [('时', 23), ('分', 59), ('秒', 59)] {
        let Some(field) = fields.next() else { break };
        if field.len() != 2 || !field.bytes().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        let value = field.parse::<u8>().ok()?;
        if value > max {
            return None;
        }
        arabic.push_str(field);
        arabic.push(unit);
        if unit != '时' && (1..=9).contains(&value) {
            chinese.push('零');
        }
        chinese.push_str(&numeral(field, false));
        chinese.push(unit);
    }
    fields.next().is_none().then_some(vec![arabic, chinese])
}
