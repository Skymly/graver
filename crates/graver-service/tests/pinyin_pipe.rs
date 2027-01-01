use graver_service::serve_pipe_once;
use graver_tsf::{KeyKind, KeyRequest, Session};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn tsf_client_talks_to_real_pinyin_service() {
    with_session(|session| {
        let mut send = |kind| session.key(key(kind)).unwrap();
        for (i, ch) in "nihao".char_indices() {
            let update = send(KeyKind::Char(ch));
            assert_eq!(update.preedit, &"nihao"[..=i]);
            assert_eq!(update.cursor, i + 1);
            assert!(update.consumed && !update.candidates.is_empty());
            if i == 4 {
                assert_eq!(update.candidates[0], "你好");
                assert_eq!(update.comments[0], "ni'hao");
            }
        }
        assert_eq!(send(KeyKind::Digit(1)).commit.as_deref(), Some("你好"));
        assert!(!send(KeyKind::Space).consumed);
        for ch in "shi".chars() {
            send(KeyKind::Char(ch));
        }
        let page = send(KeyKind::PageDown);
        assert_eq!(page.page, 1);
        assert!(page.pages > 1);
        assert_eq!(send(KeyKind::Down).selected, 1);
        assert_eq!(
            send(KeyKind::Space).commit.as_ref(),
            Some(&page.candidates[1])
        );
    });
}

#[test]
fn apostrophe_at_cursor_zero_commits_and_clears_the_remote_session() {
    with_session(|session| {
        let mut send = |kind| session.key(key(kind)).unwrap();
        assert!(!send(KeyKind::Char('\'')).consumed);
        assert_eq!(send(KeyKind::Char('a')).preedit, "a");
        assert_eq!(send(KeyKind::Left).cursor, 0);
        let end = send(KeyKind::Char('\''));
        let next = send(KeyKind::Char('i'));
        assert_eq!(next.preedit, "i");
        assert!(end.consumed && end.preedit.is_empty());
        assert_eq!(end.commit.as_deref(), Some("a'"));
    });
}

fn key(kind: KeyKind) -> KeyRequest {
    KeyRequest {
        kind,
        shift: false,
        ctrl: false,
        alt: false,
    }
}

fn with_session(test: impl FnOnce(&mut Session)) {
    let name = format!(
        r"\\.\pipe\Graver.Pinyin.{}.{:?}",
        std::process::id(),
        thread::current().id()
    );
    let ready = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| serve_pipe_once(&name, &ready));
        let start = Instant::now();
        while !ready.load(Ordering::Acquire) {
            assert!(!server.is_finished() && start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
        let mut session = Session::connect(&name).unwrap();
        session.start_pinyin().unwrap();
        test(&mut session);
        session.deactivate().unwrap();
        drop(session);
        server.join().unwrap().unwrap();
    });
}
