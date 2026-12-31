//! Release-mode smoke corpus, not a held-out estimate of Chinese typing quality.
use graver_engine::{Engine, Input, KeyEvent, KeyKind, Modifiers};
use std::time::Instant;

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

fn main() {
    let start = Instant::now();
    let mut engine = Engine::pinyin();
    let mut latencies = Vec::new();
    let (mut first, mut page) = (0, 0);
    for pass in 0..51 {
        for &(input, expected) in CASES {
            engine.handle(Input::Reset);
            for (index, ch) in input.chars().enumerate() {
                let now = Instant::now();
                let result = engine.handle(Input::Key(KeyEvent {
                    kind: KeyKind::Char(ch),
                    modifiers: Modifiers::default(),
                }));
                if pass > 0 {
                    latencies.push(now.elapsed().as_nanos());
                } else if index + 1 == input.len() {
                    let rank = result.candidates.iter().position(|c| c.text == expected);
                    first += usize::from(rank == Some(0));
                    page += usize::from(rank.is_some());
                    if rank != Some(0) {
                        println!(
                            "{input}: first={:?}, target={expected}, rank={:?}",
                            result.candidates.first().map(|c| &c.text),
                            rank.map(|n| n + 1)
                        );
                    }
                } else if input == "nihao" && index == 0 {
                    println!("session + first key: {:?}", start.elapsed());
                }
            }
        }
    }
    latencies.sort_unstable();
    println!(
        "cases={}, first={first}, page={page}, keys={}, P50={}ns P95={}ns P99={}ns",
        CASES.len(),
        latencies.len(),
        latencies[latencies.len() / 2],
        latencies[latencies.len() * 95 / 100],
        latencies[latencies.len() * 99 / 100]
    );
}
