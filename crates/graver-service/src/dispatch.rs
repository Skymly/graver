use crate::settings::{Phrases, Store};
use graver_engine::{Engine, Input, KeyEvent, KeyKind, Modifiers, PhraseBook, Update};
use graver_ipc::{
    CandidateMessage, KeyKindMessage, KeyMessage, PROTOCOL_VERSION, Request, Response, Settings,
};

pub fn dispatch(engine: &mut Engine, request: Request) -> Response {
    dispatch_with(engine, request, &Store::default())
}

pub(crate) fn dispatch_with(engine: &mut Engine, request: Request, store: &Store) -> Response {
    if request.version() != PROTOCOL_VERSION {
        return Response::Error {
            v: PROTOCOL_VERSION,
            id: request.id(),
            message: format!("unsupported protocol version {}", request.version()),
        };
    }

    match request {
        Request::LearningCount { id, .. } | Request::ClearLearning { id, .. } => {
            let clear = matches!(request, Request::ClearLearning { .. });
            match store.learning.check(clear) {
                Ok(count) => Response::Learning {
                    v: PROTOCOL_VERSION,
                    id,
                    count,
                },
                Err(_) => Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: "learning:storage".into(),
                },
            }
        }
        Request::GetPhrases { id, .. } => phrases_response(id, store.phrases()),
        Request::SavePhrases {
            id,
            revision,
            source,
            ..
        } => {
            let error = |message| Response::Error {
                v: PROTOCOL_VERSION,
                id,
                message,
            };
            let book = match PhraseBook::parse(&source) {
                Ok(book) => book,
                Err(line) => return error(format!("phrases:line:{line}")),
            };
            match store.save_phrases(revision, book) {
                Ok(state) => phrases_response(id, state),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    error("phrases:conflict".into())
                }
                Err(_) => error("phrases:write".into()),
            }
        }
        Request::GetSettings { id, .. }
        | Request::SaveSettings { id, .. }
        | Request::ResetSettings { id, .. } => {
            let write = match request {
                Request::SaveSettings { settings, .. } => Some(settings),
                Request::ResetSettings { .. } => Some(Settings::default()),
                _ => None,
            };
            if let Some(settings) = write
                && let Err(err) = store.save(settings)
            {
                return Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: format!("settings: {}", err.kind()),
                };
            }
            let (settings, recovered) = store.snapshot();
            Response::Settings {
                v: PROTOCOL_VERSION,
                id,
                settings,
                recovered,
            }
        }
        Request::StartPinyin { id, .. } => {
            *engine = Engine::pinyin();
            update_response(id, &engine.handle(Input::Reset))
        }
        Request::Ping { id, .. } => Response::Pong {
            v: PROTOCOL_VERSION,
            id,
        },
        Request::Reset { id, .. } | Request::Deactivate { id, .. } => {
            update_response(id, &engine.handle(Input::Reset))
        }
        Request::Key { id, key, .. } => {
            let (settings, _) = store.snapshot();
            if engine.preedit().is_empty() {
                engine.set_phrases(store.phrases().book);
                engine.set_learning(
                    settings.learn.then(|| store.learning.snapshot()),
                    settings.fixed_first,
                );
                engine.configure_pinyin(
                    usize::from(settings.page_size),
                    settings.correct_gn,
                    settings.fuzzy_retroflex,
                );
            }
            let mut response = update_response(id, &engine.handle(Input::Key(to_key(key))));
            if let Some(word) = engine.take_selected_word()
                && store.snapshot().0.learn
            {
                store.learning.record(word);
            }
            if let Response::Update { vertical, .. } = &mut response {
                *vertical = settings.vertical;
            }
            response
        }
    }
}

fn phrases_response(id: u64, state: Phrases) -> Response {
    Response::Phrases {
        v: PROTOCOL_VERSION,
        id,
        source: state.book.source(),
        revision: state.revision,
        recovered: state.recovered,
    }
}

fn to_key(key: KeyMessage) -> KeyEvent {
    let kind = match key.kind {
        KeyKindMessage::Char { ch } => KeyKind::Char(ch),
        KeyKindMessage::Backspace => KeyKind::Backspace,
        KeyKindMessage::Escape => KeyKind::Escape,
        KeyKindMessage::Space => KeyKind::Space,
        KeyKindMessage::Enter => KeyKind::Enter,
        KeyKindMessage::Left => KeyKind::Left,
        KeyKindMessage::Right => KeyKind::Right,
        KeyKindMessage::Up => KeyKind::Up,
        KeyKindMessage::Down => KeyKind::Down,
        KeyKindMessage::PageUp => KeyKind::PageUp,
        KeyKindMessage::PageDown => KeyKind::PageDown,
        KeyKindMessage::Delete => KeyKind::Delete,
        KeyKindMessage::Digit { n } => KeyKind::Digit(n),
        KeyKindMessage::Other => KeyKind::Other,
    };
    KeyEvent {
        kind,
        modifiers: Modifiers {
            shift: key.shift,
            ctrl: key.ctrl,
            alt: key.alt,
        },
    }
}

fn update_response(id: u64, update: &Update) -> Response {
    Response::Update {
        v: PROTOCOL_VERSION,
        id,
        preedit: update.preedit.clone(),
        selected: update.selected,
        page: update.page,
        pages: update.pages,
        cursor: update.cursor,
        vertical: false,
        candidates: update
            .candidates
            .iter()
            .map(|candidate| CandidateMessage {
                text: candidate.text.clone(),
                comment: candidate.comment.clone(),
            })
            .collect(),
        commit: update.commit.clone(),
        consumed: update.consumed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graver_ipc::KeyKindMessage;

    fn character(id: u64, ch: char) -> Request {
        Request::Key {
            v: PROTOCOL_VERSION,
            id,
            key: KeyMessage {
                kind: KeyKindMessage::Char { ch },
                shift: false,
                ctrl: false,
                alt: false,
            },
        }
    }

    #[test]
    fn key_sequence_commits_through_the_protocol() {
        let mut engine = Engine::new();
        let _ = dispatch(&mut engine, character(1, 'a'));
        let _ = dispatch(&mut engine, character(2, 'b'));
        let response = dispatch(
            &mut engine,
            Request::Key {
                v: 1,
                id: 3,
                key: KeyMessage {
                    kind: KeyKindMessage::Space,
                    shift: false,
                    ctrl: false,
                    alt: false,
                },
            },
        );
        match response {
            Response::Update {
                preedit,
                commit,
                consumed,
                candidates,
                ..
            } => {
                assert_eq!(preedit, "");
                assert_eq!(commit.as_deref(), Some("ab"));
                assert!(consumed);
                assert!(candidates.is_empty());
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn unknown_version_is_an_error_response() {
        let mut engine = Engine::new();
        let response = dispatch(&mut engine, Request::Ping { v: 99, id: 4 });
        match response {
            Response::Error { id, message, .. } => {
                assert_eq!(id, 4);
                assert!(message.contains("99"));
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }
}
