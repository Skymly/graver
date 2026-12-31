//! Release-mode smoke corpus, not a held-out estimate of Chinese typing quality.
use graver_engine::{Engine, FuzzyPairs, Input, KeyEvent, KeyKind, Modifiers, ShuangpinScheme};
use std::time::Instant;

const ROUNDS: usize = 50;

// Keep the B0 inputs, ordering and report separate from the Wave2 corpus.
const CASES: &[(&str, &str)] = &[
    ("nihao", "你好"),
    ("zhongguo", "中国"),
    ("shurufa", "输入法"),
    ("woaini", "我爱你"),
    ("jintiantianqihenhao", "今天天气很好"),
    ("zhonghuarenmingongheguo", "中华人民共和国"),
    ("nh", "你好"),
    ("zg", "中国"),
    ("xi'an", "西安"),
    ("shi", "是"),
    ("chongqing", "重庆"),
    ("yinhang", "银行"),
    ("lv", "绿"),
    ("nih", "你好"),
    ("wozaibeijing", "我在北京"),
    ("mingtianzaoshangjian", "明天早上见"),
    ("huanyingshiyong", "欢迎使用"),
    ("gongzuoshijian", "工作时间"),
    ("woxihuanzhongwen", "我喜欢中文"),
    ("zhongguorenmin", "中国人民"),
];

#[derive(Default)]
struct Stats {
    cases: usize,
    first: usize,
    page: usize,
    latencies: Vec<u128>,
}

impl Stats {
    fn include(&mut self, other: Self) {
        self.cases += other.cases;
        self.first += other.first;
        self.page += other.page;
        self.latencies.extend(other.latencies);
    }

    fn report(&mut self, label: &str) {
        self.latencies.sort_unstable();
        let keys = self.latencies.len();
        let p = |n| self.latencies[keys * n / 100];
        println!(
            "{label}cases={}, first={}, page={}, keys={keys}, P50={}ns P95={}ns P99={}ns",
            self.cases,
            self.first,
            self.page,
            p(50),
            p(95),
            p(99)
        );
    }
}

fn measure(
    label: &str,
    mut engine: Engine,
    cases: &[(&str, &str)],
    mut session_start: Option<Instant>,
) -> Stats {
    let mut stats = Stats::default();
    for pass in 0..=ROUNDS {
        for &(input, expected) in cases {
            engine.handle(Input::Reset);
            for (index, ch) in input.char_indices() {
                let kind = ch
                    .to_digit(10)
                    .map_or(KeyKind::Char(ch), |n| KeyKind::Digit(n as u8));
                let now = Instant::now();
                let result = engine.handle(Input::Key(KeyEvent {
                    kind,
                    modifiers: Modifiers::default(),
                }));
                if pass > 0 {
                    stats.latencies.push(now.elapsed().as_nanos());
                } else if let Some(start) = session_start.take() {
                    println!("session + first key: {:?}", start.elapsed());
                }

                // Reset, validation and explicit selection are not input-key samples.
                assert!(
                    result.consumed && result.commit.is_none(),
                    "{label}{input} at {index}"
                );
                assert_eq!(result.preedit, &input[..=index], "{label}{input}");
                assert_eq!(result.cursor, index + 1, "{label}{input}");
                if index + 1 != input.len() {
                    continue;
                }
                assert_eq!(result.page, 0, "{label}{input}");
                let rank = result.candidates.iter().position(|c| c.text == expected);
                if pass == 0 {
                    stats.cases += 1;
                    stats.first += usize::from(rank == Some(0));
                    stats.page += usize::from(rank.is_some());
                    if rank != Some(0) {
                        println!(
                            "{label}{input}: first={:?}, target={expected}, rank={:?}",
                            result.candidates.first().map(|c| &c.text),
                            rank.map(|n| n + 1)
                        );
                    }
                }
                let rank = rank.unwrap_or_else(|| {
                    panic!("{label}{input}: {expected} missing from first page on pass {pass}")
                });
                let chosen = engine.handle(Input::Key(KeyEvent {
                    kind: KeyKind::Choose((rank + 1) as u8),
                    modifiers: Modifiers::default(),
                }));
                assert!(
                    chosen.consumed && chosen.preedit.is_empty(),
                    "{label}{input}"
                );
                assert_eq!(chosen.commit.as_deref(), Some(expected), "{label}{input}");
            }
        }
    }
    assert_eq!(stats.cases, cases.len());
    let per_pass: usize = cases.iter().map(|(input, _)| input.len()).sum();
    assert_eq!(stats.latencies.len(), per_pass * ROUNDS);
    stats.report(label);
    stats
}

fn main() {
    let start = Instant::now();
    let baseline = measure("", Engine::pinyin(), CASES, Some(start));
    assert_eq!((baseline.cases, baseline.latencies.len()), (20, 9600));

    // Fixed keystrokes, not an encode/decode round trip using the same table.
    // The same homophones (背景 vs 北京 and 绿 vs 率) occur on each layout.
    let mut wave = Stats::default();
    for (id, nihao, zhongguo, beijing, xian, lve, lv) in [
        ("xiaohe", "nihc", "vsgo", "bwjk", "xian", "lt", "lv"),
        ("ms2003", "nihk", "vsgo", "bzj;", "xioj", "lv", "ly"),
        ("ziranma", "nihk", "vsgo", "bzjy", "xian", "lt", "lv"),
        ("sougou", "nihk", "vsgo", "bzj;", "xioj", "lt", "ly"),
        ("abc", "nihk", "asgo", "bqjy", "xioj", "lm", "lv"),
    ] {
        let mut engine = Engine::pinyin();
        engine.set_shuangpin(Some(ShuangpinScheme::preset(id).unwrap()));
        wave.include(measure(
            &format!("wave2/shuangpin/{id}: "),
            engine,
            &[
                (nihao, "你好"),
                (zhongguo, "中国"),
                (beijing, "背景"),
                (xian, "西安"),
                (lve, "略"),
                (lv, "绿"),
            ],
            None,
        ));
    }
    wave.report("wave2/shuangpin: ");

    let mut fuzzy = Engine::pinyin();
    fuzzy.set_fuzzy_pairs(FuzzyPairs {
        z_zh: true,
        c_ch: true,
        s_sh: true,
        l_n: true,
        f_h: true,
        r_l: true,
        an_ang: true,
        en_eng: true,
        in_ing: true,
        ian_iang: true,
        uan_uang: true,
    });
    wave.include(measure(
        "wave2/fuzzy: ",
        fuzzy,
        &[
            ("zongguo", "中国"),
            ("cenggong", "成功"),
            ("surufa", "输入法"),
            ("niangge", "两个"),
            ("hazhan", "发展"),
            ("liben", "日本"),
            ("fanfa", "方法"),
            ("penyou", "朋友"),
            ("minbai", "明白"),
            ("xiangzai", "现在"),
            ("guanzhou", "广州"),
        ],
        None,
    ));

    let mut traditional = Engine::pinyin();
    traditional.set_traditional(true);
    wave.include(measure(
        "wave2/traditional: ",
        traditional,
        &[
            ("toufa", "頭髮"),
            ("faxian", "發現"),
            ("ganzao", "乾燥"),
            ("ganhuo", "幹活"),
            ("huanghou", "皇后"),
            ("houmian", "後面"),
            ("miantiao", "麵條"),
            ("ruanjian", "軟件"),
            ("shi", "時"),
            ("lv", "綠"),
        ],
        None,
    ));

    for (length, input, expected) in [
        (
            120,
            "jintiantianqihenhaonihao".repeat(5),
            "今天天气很好你好".repeat(5),
        ),
        (150, "nihao".repeat(30), "你好".repeat(30)),
    ] {
        assert_eq!(input.len(), length);
        wave.include(measure(
            &format!("wave2/long{length}: "),
            Engine::pinyin(),
            &[(&input, &expected)],
            None,
        ));
    }

    wave.include(measure(
        "wave2/v-tools: ",
        Engine::pinyin(),
        &[
            ("v10050", "一万零五十"),
            ("v123.45", "人民币壹佰贰拾叁元肆角伍分"),
            ("v(12+3)*4/2", "30"),
            ("v0.1+0.2", "0.1+0.2=0.3"),
            ("v2024.2.29", "2024年2月29日"),
            ("v2026-12-31", "二〇二六年十二月三十一日"),
            ("v12:30:05", "十二时三十分零五秒"),
        ],
        None,
    ));
    wave.include(measure(
        "wave2/v-symbols: ",
        Engine::pinyin(),
        &[
            ("v1", "、"),
            ("v2", "③"),
            ("v3", "≠"),
            ("v4", "℃"),
            ("v5", "β"),
            ("v6", "→"),
            ("v7", "┌"),
            ("v8", "●"),
            ("v9", "※"),
        ],
        None,
    ));
    // Pool raw per-key samples, not per-category percentiles or the B0 corpus.
    wave.report("wave2/total: ");
}
