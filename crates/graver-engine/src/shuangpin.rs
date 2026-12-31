//! Offline, two-key shuangpin layouts. Presets and user templates share the
//! same compiler so a saved template cannot silently lose any syllables.

use std::{
    collections::BTreeMap,
    fmt::Write,
    sync::{Arc, OnceLock},
};

pub const MAX_SOURCE_BYTES: usize = 16 * 1024;

const PRESETS: [(&str, &str); 5] = [
    ("xiaohe", "小鹤双拼"),
    ("ms2003", "微软双拼 2003"),
    ("ziranma", "自然码"),
    ("sougou", "搜狗双拼"),
    ("abc", "智能 ABC"),
];

// Each row is in PRESETS order. Shared keys (e.g. ia/ua) are legal if the
// two finals never follow the same initial in the syllable inventory.
const FINALS: &[(&str, &[u8; PRESETS.len()])] = &[
    ("a", b"aaaaa"),
    ("o", b"ooooo"),
    ("e", b"eeeee"),
    ("i", b"iiiii"),
    ("u", b"uuuuu"),
    ("v", b"vyvyv"),
    ("ai", b"dllll"),
    ("ei", b"wzzzq"),
    ("ui", b"vvvvm"),
    ("ao", b"ckkkk"),
    ("ou", b"zbbbb"),
    ("iu", b"qqqqr"),
    ("ie", b"pxxxx"),
    ("ue", b"ttttm"),
    ("ve", b"tvttm"),
    ("an", b"jjjjj"),
    ("en", b"fffff"),
    ("in", b"bnnnc"),
    ("un", b"ypppn"),
    ("ang", b"hhhhh"),
    ("eng", b"ggggg"),
    ("ing", b"k;y;y"),
    ("ong", b"sssss"),
    ("ia", b"xwwwd"),
    ("ian", b"mmmmw"),
    ("iang", b"ldddt"),
    ("iao", b"ncccz"),
    ("iong", b"sssss"),
    ("ua", b"xwwwd"),
    ("uai", b"kyyyc"),
    ("uan", b"rrrrp"),
    ("uang", b"ldddt"),
    ("uo", b"ooooo"),
];

// Syllables in decreasing aggregate base.tsv frequency per initial. Store
// the order, not the counts: a first-key lookup never scans the dictionary.
const SYLLABLES: &[(&str, &str)] = &[
    (
        "b",
        "bu bei bao bi bian ba bing ben ban biao bai bo bie bang bin beng biang bong",
    ),
    (
        "c",
        "ci cai cong cun ce can ceng cao cuo cang cu cui ca cuan cen cou cei",
    ),
    (
        "ch",
        "cheng chu chang chan chi cha chuan chao chong chen che chuang chun chou chui chai chuo chuai chua",
    ),
    (
        "d",
        "da dao di de dong dui dai dan dian duo du deng dang dou ding duan diao dun die diu dei den dia din",
    ),
    ("f", "fu fa fang fen fan feng fei fou fo fiao"),
    (
        "g",
        "guo ge gong guan gao gu gan gui gai guang gou gang geng gen gei gua guai gun ga",
    ),
    (
        "h",
        "he hui hua hou hai hu huo hao han huang huan hong hen hang hun hei huai heng ha",
    ),
    (
        "j",
        "ji jian jing jin jia jie jiu jiao ju jiang jun jue juan jiong",
    ),
    (
        "k",
        "ke kai kan kou kong kao kuai kuang ku kang kuo kuan kun kui ka ken kua keng kei",
    ),
    (
        "l",
        "li le lai liang ling lu lian liu lv lao luo lei liao lin lun la lie lan long lou lang luan lve leng lia lo len",
    ),
    (
        "m",
        "men ming mei min mian mu ma mi me mo mao man mai meng miao mou mang mie miu",
    ),
    (
        "n",
        "nian ni na nan neng nei nv nong nao nu ning nai niu ne niang nuo nin niao nuan nie nang nen nve nou nun nia",
    ),
    (
        "p",
        "ping pin pai pi po pian pu pei pan pao peng pa pang piao pen pie pou",
    ),
    (
        "q",
        "qi qu qing quan qian que qiu qiang qin qiao qie qun qiong qia",
    ),
    (
        "r",
        "ren ru ran ri rong rang re ruo rou reng ruan rao rui run rua",
    ),
    (
        "s",
        "si suo san su sui se song suan sai sun sou sa sao sen sang seng",
    ),
    (
        "sh",
        "shi sheng shang shu shou shen shuo she shan shui shao sha shuang shun shuai shua shai shuan shei",
    ),
    (
        "t",
        "ta tong ti tian tai tou tu ting tiao tan te tang tao tui tuan tie tuo teng tun tei",
    ),
    ("w", "wei wu wo wen wang wan wai wa weng wong"),
    (
        "x",
        "xiang xing xian xi xin xiao xue xia xie xu xuan xun xiu xiong",
    ),
    (
        "y",
        "yi you yu yuan ye yao yan yang ying yin yong yue ya yun yo",
    ),
    (
        "z",
        "zai zi zuo zu zui zong zao ze zou zeng zen zan za zang zun zei zuan",
    ),
    (
        "zh",
        "zhi zhong zhe zhu zheng zhang zhan zhen zhou zhao zhuan zhuang zhun zhuo zha zhai zhui zhua zhei zhuai",
    ),
];

// Zero initials use a dedicated pair, not a synthetic consonant.
const ZERO: &[(&str, &str, &str)] = &[
    ("er", "er", "or"),
    ("an", "an", "oj"),
    ("e", "ee", "oe"),
    ("ai", "ai", "ol"),
    ("a", "aa", "oa"),
    ("ou", "ou", "ob"),
    ("ao", "ao", "ok"),
    ("en", "en", "of"),
    ("ang", "ah", "oh"),
    ("o", "oo", "oo"),
    ("ei", "ei", "oz"),
    ("eng", "eg", "og"),
];

#[derive(Debug)]
pub struct ShuangpinScheme {
    pub id: &'static str,
    pub name: &'static str,
    source: String,
    by_pair: BTreeMap<[u8; 2], &'static str>,
    by_syllable: BTreeMap<&'static str, [u8; 2]>,
    prefixes: [Vec<&'static str>; 26],
}

impl ShuangpinScheme {
    pub fn preset(id: &str) -> Option<Arc<Self>> {
        static CACHE: [OnceLock<Arc<ShuangpinScheme>>; PRESETS.len()] =
            [const { OnceLock::new() }; PRESETS.len()];
        let index = PRESETS.iter().position(|p| p.0 == id)?;
        let (id, name) = PRESETS[index];
        let scheme = CACHE[index].get_or_init(|| {
            let mut source = String::new();
            for &(initial, _) in SYLLABLES {
                let key = match (id, initial) {
                    ("abc", "zh") => "a",
                    ("abc", "ch") => "e",
                    ("abc", "sh") => "v",
                    (_, "zh") => "v",
                    (_, "ch") => "i",
                    (_, "sh") => "u",
                    _ => initial,
                };
                writeln!(source, "initial {initial} {key}").unwrap();
            }
            for &(rhyme, keys) in FINALS {
                writeln!(source, "final {rhyme} {}", char::from(keys[index])).unwrap();
            }
            for &(syllable, direct, prefixed) in ZERO {
                let pair = match id {
                    "xiaohe" | "ziranma" => direct,
                    "abc" if syllable == "ei" => "oq",
                    _ => prefixed,
                };
                writeln!(source, "zero {syllable} {pair}").unwrap();
            }
            Arc::new(Self {
                id,
                name,
                ..Self::parse(&source).expect("invalid built-in shuangpin layout")
            })
        });
        Some(Arc::clone(scheme))
    }

    /// A complete template consists of `initial zh v`, `final ao c` and
    /// `zero ai ai` rules, one per line. Blank lines and # comments are kept.
    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err("双拼方案不能超过 16 KiB".into());
        }
        let mut initials = BTreeMap::new();
        let mut finals = BTreeMap::new();
        let mut zeros = BTreeMap::new();
        for (index, line) in source.lines().enumerate() {
            let error = |reason: &str| format!("第 {} 行：{reason}", index + 1);
            if line.chars().any(|ch| ch.is_control() && ch != '\t') {
                return Err(error("格式错误"));
            }
            let line = line.trim_ascii();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_ascii_whitespace();
            let (Some(kind), Some(sound), Some(key), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(error("格式错误"));
            };
            let sound = match sound {
                "ü" => "v",
                "üe" => "ve",
                _ => sound,
            };
            let (table, known, valid_key) = match kind {
                "initial" => (
                    &mut initials,
                    SYLLABLES.iter().any(|s| s.0 == sound),
                    matches!(key.as_bytes(), [b'a'..=b'z']),
                ),
                "final" => (
                    &mut finals,
                    FINALS.iter().any(|s| s.0 == sound),
                    matches!(key.as_bytes(), [b'a'..=b'z' | b';']),
                ),
                "zero" => (
                    &mut zeros,
                    ZERO.iter().any(|s| s.0 == sound),
                    matches!(key.as_bytes(), [b'a'..=b'z', b'a'..=b'z' | b';']),
                ),
                _ => return Err(error("格式错误")),
            };
            if !known {
                return Err(error("未知音素"));
            }
            if !valid_key {
                return Err(error("非法键位"));
            }
            if table.insert(sound, key).is_some() {
                return Err(error("重复定义"));
            }
        }

        let mut scheme = Self {
            id: "custom",
            name: "自定义双拼",
            source: source.into(),
            by_pair: BTreeMap::new(),
            by_syllable: BTreeMap::new(),
            prefixes: std::array::from_fn(|_| Vec::new()),
        };
        for &(initial, readings) in SYLLABLES {
            let first = initials
                .get(initial)
                .ok_or_else(|| format!("缺少声母：{initial}"))?;
            for syllable in readings.split_ascii_whitespace() {
                let rhyme = &syllable[initial.len()..];
                let second = finals
                    .get(rhyme)
                    .ok_or_else(|| format!("缺少韵母：{rhyme}"))?;
                scheme.register(syllable, [first.as_bytes()[0], second.as_bytes()[0]])?;
            }
        }
        for &(syllable, _, _) in ZERO {
            let key = zeros
                .get(syllable)
                .ok_or_else(|| format!("缺少零声母：{syllable}"))?;
            scheme.register(syllable, [key.as_bytes()[0], key.as_bytes()[1]])?;
        }
        // After j/q/x/y the dots on u are omitted. Accept both spellings
        // without taking a key from an explicitly mapped reading.
        for (syllable, rhyme) in [
            ("jue", "ve"),
            ("que", "ve"),
            ("xue", "ve"),
            ("yue", "ve"),
            ("nve", "ue"),
            ("lve", "ue"),
            ("ju", "v"),
            ("qu", "v"),
            ("xu", "v"),
            ("yu", "v"),
        ] {
            let first = scheme.by_syllable[syllable][0];
            scheme
                .by_pair
                .entry([first, finals[rhyme].as_bytes()[0]])
                .or_insert(syllable);
        }
        Ok(scheme)
    }

    fn register(&mut self, syllable: &'static str, pair: [u8; 2]) -> Result<(), String> {
        let reading = self.by_pair.entry(pair).or_insert(syllable);
        if *reading != syllable {
            match (*reading, syllable) {
                // Both o and uo use O in the five conventional layouts.
                ("lo", "luo") | ("luo", "lo") => *reading = "luo",
                _ => return Err(format!("键位冲突：{reading} 与 {syllable}")),
            }
        }
        self.by_syllable.insert(syllable, pair);
        self.prefixes[usize::from(pair[0] - b'a')].push(syllable);
        Ok(())
    }

    pub fn source(&self) -> String {
        self.source.clone()
    }

    pub fn decode(&self, key_pair: &str) -> Option<&str> {
        self.by_pair.get(key_pair.as_bytes()).copied()
    }

    /// The particle lo is also available when its pair is shared with luo.
    pub fn alternate(&self, pair: &str) -> Option<&str> {
        (self.encode("lo") == Some(pair) && self.decode(pair) == Some("luo")).then_some("lo")
    }

    pub fn prefixes(&self, first: char) -> Vec<&str> {
        if !first.is_ascii_lowercase() {
            return Vec::new();
        }
        self.prefixes[usize::from(first as u8 - b'a')].clone()
    }

    /// Canonical dictionary spelling is ASCII: nv/lv, nve/lve, but ju/qu/xu/yu.
    pub fn encode(&self, syllable: &str) -> Option<&str> {
        let normalized;
        let syllable = match syllable {
            "lü" => "lv",
            "nü" => "nv",
            "lüe" | "lue" => "lve",
            "nüe" | "nue" => "nve",
            "ü" | "v" => "yu",
            s if s.len() <= 6
                && s.starts_with(['j', 'q', 'x', 'y'])
                && s[1..].starts_with(['v', 'ü']) =>
            {
                normalized = s.replacen(['v', 'ü'], "u", 1);
                &normalized
            }
            s => s,
        };
        std::str::from_utf8(self.by_syllable.get(syllable)?).ok()
    }
}

#[cfg(test)]
#[path = "shuangpin/tests.rs"]
mod tests;
