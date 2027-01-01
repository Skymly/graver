//! Measure the real TSF pipe client against an isolated release process.
use graver_tsf::{KeyKind, KeyRequest, Session};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Service(Child);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn report(label: &str, mut samples: Vec<Duration>) {
    samples.sort_unstable();
    let p = |n| samples[samples.len() * n / 100];
    println!(
        "{label}: n={} p50={:?} p95={:?} p99={:?}",
        samples.len(),
        p(50),
        p(95),
        p(99)
    );
}

fn replay(session: &mut Session, code: &str, target: &str, samples: &mut Vec<Duration>) {
    for (index, kind) in code
        .chars()
        .map(KeyKind::Char)
        .chain([KeyKind::Space])
        .enumerate()
    {
        let now = Instant::now();
        let update = session
            .key(KeyRequest {
                kind,
                shift: false,
                ctrl: false,
                alt: false,
            })
            .unwrap();
        let elapsed = now.elapsed();
        assert!(update.consumed, "{code} at {index}");
        if kind == KeyKind::Space {
            assert_eq!(update.commit.as_deref(), Some(target));
            assert!(update.preedit.is_empty());
        } else {
            assert!(update.commit.is_none());
            assert_eq!(update.preedit, &code[..=index]);
            assert_eq!(update.cursor, index + 1);
            samples.push(elapsed);
        }
    }
}

fn main() {
    let id = std::process::id();
    let exe = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("graver-service.exe");
    let pipe = format!("{}.Test.{id}", graver_service::user_pipe_name().unwrap());
    let start = Instant::now();
    let mut child = Service(
        Command::new(exe)
            .args(["--test-instance", &id.to_string()])
            .env_remove("LOCALAPPDATA")
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut session = loop {
        if let Ok(session) = Session::connect(&pipe) {
            break session;
        }
        assert!(child.0.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    };
    session.start_pinyin().unwrap();
    println!("spawn through start_pinyin: {:?}", start.elapsed());
    let mut ping = Vec::new();
    let mut keys = Vec::new();
    let mut long = Vec::new();
    for _ in 0..100 {
        let now = Instant::now();
        session.ping().unwrap();
        ping.push(now.elapsed());
        for (code, target) in [
            ("nihao", "你好"),
            ("shi", "是"),
            ("jintiantianqihenhao", "今天天气很好"),
        ] {
            let samples = if code.len() > 10 {
                &mut long
            } else {
                &mut keys
            };
            replay(&mut session, code, target, samples);
        }
    }
    println!("first key: {:?}", keys[0]);
    report("ping", ping);
    report("short", keys);
    report("sentence", long);

    // Only after the original reports, warm up the new input once and
    // collect its 50 full compositions in a separate sample population.
    let code = "jintiantianqihenhaonihao".repeat(5);
    let target = "今天天气很好你好".repeat(5);
    assert_eq!(code.len(), 120);
    let mut extended = Vec::with_capacity(50 * code.len());
    replay(&mut session, &code, &target, &mut extended);
    extended.clear();
    for _ in 0..50 {
        replay(&mut session, &code, &target, &mut extended);
    }
    assert_eq!(extended.len(), 6000);
    report("sentence120", extended);
}
