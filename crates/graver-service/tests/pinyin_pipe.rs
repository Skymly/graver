use graver_service::serve_pipe_once;
use graver_tsf::{KeyKind, KeyRequest, Session};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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
        assert_eq!(send(KeyKind::Char('\'')).commit.as_deref(), Some("‘"));
        assert_eq!(send(KeyKind::Char('a')).preedit, "a");
        assert_eq!(send(KeyKind::Left).cursor, 0);
        let end = send(KeyKind::Char('\''));
        let next = send(KeyKind::Char('i'));
        assert_eq!(next.preedit, "i");
        assert!(end.consumed && end.preedit.is_empty());
        assert_eq!(end.commit.as_deref(), Some("a'"));
    });
}

#[test]
fn quote_state_is_per_connection_and_shortcuts_cannot_toggle_it() {
    with_session(|first| {
        let quote = key(KeyKind::Char('"'));
        assert_eq!(first.key(quote).unwrap().commit.as_deref(), Some("“"));
        for (ctrl, alt) in [(true, false), (false, true)] {
            let reply = first.key(KeyRequest { ctrl, alt, ..quote }).unwrap();
            assert!(!reply.consumed && reply.commit.is_none());
        }
        with_session(|second| {
            assert_eq!(second.key(quote).unwrap().commit.as_deref(), Some("“"));
        });
        assert_eq!(first.key(quote).unwrap().commit.as_deref(), Some("”"));
    });
}

#[test]
fn punctuation_and_numbers_survive_the_handwritten_protocol() {
    with_session(|session| {
        let mut send = |kind| session.key(key(kind)).unwrap();
        let mut decimal = String::new();
        for ch in "3.14".chars() {
            let update = send(match ch.to_digit(10) {
                Some(n) => KeyKind::Digit(n as u8),
                None => KeyKind::Char(ch),
            });
            if update.consumed {
                decimal.push_str(&update.commit.unwrap());
            } else {
                decimal.push(ch);
            }
        }
        assert_eq!(decimal, "3.14");
        for (code, expected) in [("nihao.", "你好。"), ("\"nihao\"", "“你好”")] {
            let mut text = String::new();
            for ch in code.chars() {
                let update = send(KeyKind::Char(ch));
                assert!(update.consumed);
                assert_eq!(update.commit_cursor_back, 0);
                if let Some(commit) = update.commit {
                    text.push_str(&commit);
                }
            }
            assert_eq!(text, expected);
        }
    });
}

fn replay(session: &mut Session, code: &str) -> graver_tsf::CompositionUpdate {
    let mut last = None;
    for (index, ch) in code.char_indices() {
        let kind = ch
            .to_digit(10)
            .map_or(KeyKind::Char(ch), |n| KeyKind::Digit(n as u8));
        let update = session
            .key(KeyRequest {
                shift: ch.is_ascii_uppercase() || matches!(ch, '@' | '?' | ':' | '&'),
                ..key(kind)
            })
            .unwrap();
        assert!(update.consumed && update.commit.is_none());
        assert_eq!(update.preedit, &code[..=index]);
        assert_eq!(update.cursor, index + 1);
        last = Some(update);
    }
    last.unwrap()
}

#[test]
fn v_tools_cross_the_bounded_handwritten_protocol_with_correct_selection_semantics() {
    with_session(|client| {
        for (code, expected) in [
            ("v10050", "一万零五十"),
            ("v123.45", "人民币壹佰贰拾叁元肆角伍分"),
            ("v(12+3)*4/2", "30"),
            ("v2024.2.29", "2024年2月29日"),
            ("v2026-12-31", "2026年12月31日"),
            ("v12:30:05", "12时30分05秒"),
        ] {
            let update = replay(client, code);
            assert!(update.v_mode && !update.number_select);
            assert_eq!(update.candidates[0], expected);
            let commit = client.key(key(KeyKind::Space)).unwrap();
            assert!(!commit.v_mode && !commit.can_undo_learning);
            assert_eq!(commit.commit.as_deref(), Some(expected));
        }
        for code in ["v2025.2.29", "v2026.13.1", "v3/0", "v((1)"] {
            assert!(replay(client, code).candidates.is_empty());
            assert!(client.key(key(KeyKind::Escape)).unwrap().preedit.is_empty());
        }
        for n in 1..=9 {
            let code = format!("v{n}");
            let first = replay(client, &code);
            let click = client.key(key(KeyKind::Choose(2))).unwrap();
            assert_eq!(click.commit.as_ref(), Some(&first.candidates[1]));
            replay(client, &code);
            let next = client.key(key(KeyKind::PageDown)).unwrap();
            assert!(next.number_select && next.page == 1);
            assert_eq!(
                client.key(key(KeyKind::Digit(1))).unwrap().commit.as_ref(),
                Some(&next.candidates[0])
            );
        }
    });
}

#[test]
fn addresses_and_mixed_case_reach_the_real_service_without_case_folding() {
    with_session(|session| {
        for address in [
            "https://example.org/a?b=1",
            "a@b.cn",
            "www.example.org/a-b%20x&y=2",
        ] {
            let page = replay(session, address);
            assert!(page.candidates.is_empty());
            assert_eq!(
                session.key(key(KeyKind::Space)).unwrap().commit.as_deref(),
                Some(address)
            );
        }
        for (code, expected) in [("xiaoCase", "小Case"), ("iPhone", "iPhone")] {
            let page = replay(session, code);
            assert_eq!(page.candidates[0], expected);
            assert_eq!(
                session.key(key(KeyKind::Space)).unwrap().commit.as_deref(),
                Some(expected)
            );
        }
        replay(session, "ni@");
        assert_eq!(
            session.key(key(KeyKind::Backspace)).unwrap().candidates[0],
            "你"
        );
        assert!(
            session
                .key(key(KeyKind::Escape))
                .unwrap()
                .preedit
                .is_empty()
        );
    });
}

#[test]
fn hundred_key_middle_edit_and_undo_round_trip() {
    with_session(|session| {
        let code = "nihao".repeat(24);
        let page = replay(session, &code);
        let mut send = |kind| session.key(key(kind)).unwrap();
        assert_eq!(page.candidates[0], "你好".repeat(24));
        for _ in 0..60 {
            send(KeyKind::Left);
        }
        assert_eq!(send(KeyKind::Char('x')).cursor, 61);
        send(KeyKind::Left);
        assert_eq!(send(KeyKind::Delete).preedit, code);
        for _ in 0..2 {
            send(KeyKind::Digit(0));
            send(KeyKind::Digit(1));
        }
        assert_eq!(
            send(KeyKind::Backspace).preedit,
            format!("你{}", &code[2..])
        );
        assert_eq!(send(KeyKind::Backspace).preedit, code);
        assert_eq!(
            send(KeyKind::Space).commit.as_ref(),
            Some(&page.candidates[0])
        );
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
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let name = format!(
        "{}.Test.{}.{}",
        graver_service::user_pipe_name().unwrap(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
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
