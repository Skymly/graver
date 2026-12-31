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
    let mut first = true;
    for _ in 0..100 {
        let now = Instant::now();
        session.ping().unwrap();
        ping.push(now.elapsed());
        for (code, target) in [
            ("nihao", "你好"),
            ("shi", "是"),
            ("jintiantianqihenhao", "今天天气很好"),
        ] {
            for kind in code.chars().map(KeyKind::Char).chain([KeyKind::Space]) {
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
                if first {
                    println!("first key: {elapsed:?}");
                    first = false;
                }
                assert!(update.consumed);
                if kind == KeyKind::Space {
                    assert_eq!(update.commit.as_deref(), Some(target));
                } else if code.len() > 10 {
                    long.push(elapsed);
                } else {
                    keys.push(elapsed);
                }
            }
        }
    }
    report("ping", ping);
    report("short", keys);
    report("sentence", long);
}
