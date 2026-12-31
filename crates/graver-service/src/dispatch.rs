use crate::settings::{Phrases, Store};
use graver_engine::{
    Engine, FuzzyPairs, Input, KeyBindings, KeyEvent, KeyKind, Modifiers, PhraseBook, Punctuation,
    ShuangpinScheme, Update,
};
use graver_ipc::{
    CandidateMessage, InputMode, KeyKindMessage, KeyMessage, LearnedEntry, PROTOCOL_VERSION,
    ProtocolError, Request, Response, SchemeId, Settings, decode_request,
};
use std::sync::Arc;
use std::time::Instant;

pub fn dispatch(engine: &mut Engine, request: Request) -> Response {
    dispatch_with(engine, request, &Store::default())
}

pub(crate) fn dispatch_frame(
    engine: &mut Engine,
    payload: &[u8],
    store: &Store,
    now: Instant,
) -> Result<Response, ProtocolError> {
    match decode_request(payload) {
        Ok(request) => Ok(dispatch_at(engine, request, store, now)),
        Err(error) => {
            // Unknown bindings are not a second configuration language. Only
            // recover the envelope for a rejection; never echo submitted data.
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(payload)
                && value["op"] == "save_settings"
                && value["v"] == PROTOCOL_VERSION
                && let Some(id) = value["id"].as_u64()
            {
                return Ok(Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: "设置格式无效。仅支持预定义按键，不支持 Ctrl 或 Alt 组合键。".into(),
                });
            }
            Err(error)
        }
    }
}

pub(crate) fn dispatch_with(engine: &mut Engine, request: Request, store: &Store) -> Response {
    dispatch_at(engine, request, store, Instant::now())
}

fn dispatch_at(engine: &mut Engine, request: Request, store: &Store, now: Instant) -> Response {
    if request.version() != PROTOCOL_VERSION {
        return Response::Error {
            v: PROTOCOL_VERSION,
            id: request.id(),
            message: format!("unsupported protocol version {}", request.version()),
        };
    }

    match request {
        Request::ExportConfig { id, .. } | Request::ImportConfig { id, .. } => {
            let result = match request {
                Request::ImportConfig { source, .. } => store.import_config(&source),
                _ => store.export_config(),
            };
            match result {
                Ok(source) => Response::ConfigPackage {
                    v: PROTOCOL_VERSION,
                    id,
                    source,
                },
                Err(message) => Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: message.into(),
                },
            }
        }
        Request::ListDictionaries { id, .. }
        | Request::InstallDictionary { id, .. }
        | Request::EnableDictionary { id, .. }
        | Request::DeleteDictionary { id, .. } => {
            let result = match request {
                Request::InstallDictionary { name, source, .. } => {
                    store.install_dictionary(&name, &source)
                }
                Request::EnableDictionary { name, enabled, .. } => {
                    store.enable_dictionary(&name, enabled)
                }
                Request::DeleteDictionary { name, .. } => store.delete_dictionary(&name),
                _ => Ok(()),
            };
            if let Err(e) = result {
                let message = match e.kind() {
                    std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData => {
                        "dictionary:invalid"
                    }
                    std::io::ErrorKind::AlreadyExists => "dictionary:exists",
                    std::io::ErrorKind::NotFound => "dictionary:missing",
                    _ => "dictionary:write",
                };
                return Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: message.into(),
                };
            }
            Response::Dictionaries {
                v: PROTOCOL_VERSION,
                id,
                entries: store.dictionaries(),
            }
        }
        Request::GetPinned { id, .. } | Request::SavePinned { id, .. } => {
            let pinned = if let Request::SavePinned {
                revision, entries, ..
            } = request
            {
                match store.save_pinned(revision, entries) {
                    Ok(state) => state,
                    Err(e) => {
                        let message = match e.kind() {
                            std::io::ErrorKind::WouldBlock => "pinned:conflict",
                            std::io::ErrorKind::InvalidInput => "pinned:invalid",
                            _ => "pinned:write",
                        };
                        return Response::Error {
                            v: PROTOCOL_VERSION,
                            id,
                            message: message.into(),
                        };
                    }
                }
            } else {
                store.pinned()
            };
            Response::Pinned {
                v: PROTOCOL_VERSION,
                id,
                entries: Arc::unwrap_or_clone(pinned.entries),
                revision: pinned.revision,
                recovered: pinned.recovered,
            }
        }
        Request::ListLearning { id, .. } | Request::DeleteLearning { id, .. } => {
            let result = if let Request::DeleteLearning { word, .. } = request {
                if word.is_empty() || word.len() > 48 || word.chars().any(char::is_control) {
                    return Response::Error {
                        v: PROTOCOL_VERSION,
                        id,
                        message: "learning:invalid".into(),
                    };
                }
                store.learning.delete(&word)
            } else {
                store.learning.check(false).map(|_| ())
            };
            if result.is_err() {
                return Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: "learning:storage".into(),
                };
            }
            let mut entries: Vec<_> = store
                .learning
                .snapshot()
                .iter()
                .map(|(word, &count)| LearnedEntry {
                    word: word.clone(),
                    count,
                })
                .collect();
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.count));
            Response::Learned {
                v: PROTOCOL_VERSION,
                id,
                entries,
            }
        }
        Request::GetShuangpin { id, scheme, .. } => {
            let state = store.shuangpin();
            let selected = preset(scheme).unwrap_or(state.scheme);
            Response::Shuangpin {
                v: PROTOCOL_VERSION,
                id,
                revision: state.revision,
                source: selected.source(),
                recovered: state.recovered,
            }
        }
        Request::SaveShuangpin {
            id,
            revision,
            source,
            validate_only,
            ..
        } => {
            let error = |message| Response::Error {
                v: PROTOCOL_VERSION,
                id,
                message,
            };
            let scheme = match ShuangpinScheme::parse(&source) {
                Ok(value) => Arc::new(value),
                Err(reason) => return error(format!("shuangpin:invalid:{reason}")),
            };
            let state = if validate_only {
                store.shuangpin()
            } else {
                match store.save_shuangpin(revision, scheme) {
                    Ok(state) => state,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        return error("shuangpin:conflict".into());
                    }
                    Err(_) => return error("shuangpin:write".into()),
                }
            };
            Response::Shuangpin {
                v: PROTOCOL_VERSION,
                id,
                revision: state.revision,
                source,
                recovered: state.recovered,
            }
        }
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
                && let Err(message) = store.save(settings)
            {
                return Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: message.into(),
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
        Request::Ping { id, .. } => Response::Pong {
            v: PROTOCOL_VERSION,
            id,
        },
        Request::StartPinyin { id, .. }
        | Request::Reset { id, .. }
        | Request::Deactivate { id, .. } => {
            if matches!(request, Request::StartPinyin { .. }) {
                *engine = Engine::pinyin();
            }
            let update = engine.handle(Input::Reset);
            update_response(id, update, store.snapshot().0, engine)
        }
        Request::Key {
            id,
            key:
                key @ KeyMessage {
                    kind:
                        KeyKindMessage::Pin { .. }
                        | KeyKindMessage::Unpin { .. }
                        | KeyKindMessage::Forget { .. },
                    ..
                },
            ..
        } => {
            let Some(update) = menu(engine, key, store) else {
                return Response::Error {
                    v: PROTOCOL_VERSION,
                    id,
                    message: "candidate:unavailable".into(),
                };
            };
            update_response(id, update, store.snapshot().0, engine)
        }
        Request::Key { id, key, .. } => {
            let settings = if engine.preedit().is_empty() {
                let snapshot = store.composition();
                let settings = snapshot.settings;
                if matches!(
                    key.kind,
                    KeyKindMessage::Backspace | KeyKindMessage::UndoLearning
                ) && !key.ctrl
                    && !key.alt
                    && !key.shift
                    && let Some((word, token)) = engine.undo_learning_at(now)
                {
                    store.learning.undo(&word, token);
                }
                engine.set_traditional(settings.traditional);
                engine.set_pinned(snapshot.pins);
                engine.set_dictionaries(store.dictionary_words());
                engine.set_punctuation(Punctuation {
                    chinese_punctuation: settings.chinese_punctuation,
                    full_width: settings.full_width,
                    auto_pair_punctuation: settings.auto_pair_punctuation,
                });
                engine.set_phrases(snapshot.phrases);
                engine.set_learning(
                    settings.learn.then(|| store.learning.snapshot()),
                    settings.fixed_first,
                );
                engine.configure_pinyin(
                    usize::from(settings.page_size),
                    settings.correct_gn,
                    settings.fuzzy_retroflex,
                );
                engine.set_key_bindings(bindings(settings));
                engine.set_shuangpin(if settings.input_mode == InputMode::Shuangpin {
                    snapshot
                        .layout
                        .or_else(|| preset(settings.shuangpin_scheme))
                } else {
                    None
                });
                let f = settings.fuzzy;
                engine.set_fuzzy_pairs(FuzzyPairs {
                    z_zh: f.z_zh || settings.fuzzy_retroflex,
                    c_ch: f.c_ch || settings.fuzzy_retroflex,
                    s_sh: f.s_sh || settings.fuzzy_retroflex,
                    l_n: f.l_n,
                    f_h: f.f_h,
                    r_l: f.r_l,
                    an_ang: f.an_ang,
                    en_eng: f.en_eng,
                    in_ing: f.in_ing,
                    ian_iang: f.ian_iang,
                    uan_uang: f.uan_uang,
                });
                settings
            } else {
                store.snapshot().0
            };
            let update = engine.handle(Input::Key(to_key(key)));
            if let Some(word) = engine.take_selected_word()
                && store.snapshot().0.learn
                && let Some(token) = store.learning.record(word.clone())
            {
                engine.learned_at(word, token, now);
            }
            update_response(id, update, settings, engine)
        }
    }
}

fn menu(engine: &mut Engine, key: KeyMessage, store: &Store) -> Option<Update> {
    use KeyKindMessage::{Forget, Pin, Unpin};
    if key.ctrl || key.alt || key.shift {
        return None;
    }
    let (Pin { n } | Unpin { n } | Forget { n }) = key.kind else {
        return None;
    };
    let target = engine.menu_target(n)?;
    match key.kind {
        Forget { .. } if target.learned => store.learning.delete(target.word).ok()?,
        Pin { .. } | Unpin { .. } => {
            let state = store.pinned();
            let mut entries = Arc::unwrap_or_clone(state.entries);
            let index = entries
                .iter()
                .position(|e| e.code == target.code && e.word == target.word);
            match (key.kind, index, target.pinned) {
                (Pin { .. }, None, false) => entries.insert(
                    0,
                    graver_ipc::PinnedEntry {
                        code: target.code.into(),
                        word: target.word.into(),
                    },
                ),
                (Unpin { .. }, Some(index), true) => {
                    entries.remove(index);
                }
                _ => return None,
            }
            store.save_pinned(state.revision, entries).ok()?;
        }
        _ => return None,
    }
    engine.refresh_ranking(store.pinned().book, store.learning.snapshot())
}

fn preset(id: SchemeId) -> Option<Arc<ShuangpinScheme>> {
    (id != SchemeId::Custom).then(|| {
        ShuangpinScheme::preset(id.name()).expect("all preset IDs are compiled into the engine")
    })
}

fn bindings(s: Settings) -> KeyBindings {
    KeyBindings {
        page_pgup_pgdn: s.page_pgup_pgdn,
        page_minus_equal: s.page_minus_equal,
        page_comma_period: s.page_comma_period,
        page_brackets: s.page_brackets,
        page_tab: s.page_tab,
        bracket_select: s.bracket_select,
        second_third_semicolon_quote: s.second_third_semicolon_quote,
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
        KeyKindMessage::PanelPageUp => KeyKind::PanelPageUp,
        KeyKindMessage::PanelPageDown => KeyKind::PanelPageDown,
        KeyKindMessage::Tab => KeyKind::Tab,
        KeyKindMessage::Delete => KeyKind::Delete,
        KeyKindMessage::Digit { n } => KeyKind::Digit(n),
        KeyKindMessage::Choose { n } => KeyKind::Choose(n),
        KeyKindMessage::Other
        | KeyKindMessage::UndoLearning
        | KeyKindMessage::Pin { .. }
        | KeyKindMessage::Unpin { .. }
        | KeyKindMessage::Forget { .. } => KeyKind::Other,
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

fn update_response(id: u64, update: Update, settings: Settings, engine: &Engine) -> Response {
    // TSF must predict the same key map that started the current composition.
    let keys = engine
        .key_bindings()
        .filter(|_| !update.preedit.is_empty())
        .unwrap_or_else(|| bindings(settings));
    let (input_mode, shuangpin_scheme) = if update.preedit.is_empty() {
        (settings.input_mode, settings.shuangpin_scheme)
    } else if let Some(scheme) = engine.shuangpin() {
        (
            InputMode::Shuangpin,
            SchemeId::from_name(scheme.id).unwrap_or(SchemeId::Custom),
        )
    } else {
        (InputMode::FullPinyin, settings.shuangpin_scheme)
    };
    Response::Update {
        v: PROTOCOL_VERSION,
        id,
        preedit: update.preedit,
        selected: update.selected,
        page: update.page,
        pages: update.pages,
        cursor: update.cursor,
        vertical: settings.vertical,
        chinese_punctuation: settings.chinese_punctuation,
        full_width: settings.full_width,
        auto_pair_punctuation: settings.auto_pair_punctuation,
        page_pgup_pgdn: keys.page_pgup_pgdn,
        page_minus_equal: keys.page_minus_equal,
        page_comma_period: keys.page_comma_period,
        page_brackets: keys.page_brackets,
        page_tab: keys.page_tab,
        bracket_select: keys.bracket_select,
        second_third_semicolon_quote: keys.second_third_semicolon_quote,
        input_mode,
        shuangpin_scheme,
        traditional: settings.traditional,
        can_undo_learning: engine.can_undo_learning(),
        v_mode: engine.in_v_mode(),
        number_select: engine.number_select(),
        candidates: update
            .candidates
            .into_iter()
            .enumerate()
            .map(|(index, candidate)| {
                let target = engine.menu_target(index as u8 + 1);
                CandidateMessage {
                    text: candidate.text,
                    comment: candidate.comment,
                    can_pin: target.is_some_and(|t| {
                        !t.pinned && t.code.len() <= 64 && t.word.encode_utf16().count() <= 32
                    }),
                    pinned: target.is_some_and(|t| t.pinned),
                    learned: target.is_some_and(|t| t.learned),
                }
            })
            .collect(),
        commit: update.commit,
        commit_cursor_back: update.commit_cursor_back,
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
    fn settings_do_not_reinterpret_an_in_flight_double_pinyin_pair() {
        let previous = Store::configured(Settings {
            input_mode: InputMode::Shuangpin,
            ..Settings::default()
        });
        let next = Store::configured(Settings {
            input_mode: InputMode::Shuangpin,
            shuangpin_scheme: SchemeId::Ms2003,
            ..Settings::default()
        });
        let mut engine = Engine::pinyin();
        for (index, ch) in "nihc".char_indices() {
            let store = if index == 0 { &previous } else { &next };
            let reply = dispatch_with(&mut engine, character(index as u64 + 1, ch), store);
            assert!(matches!(
                reply,
                Response::Update {
                    shuangpin_scheme: SchemeId::Xiaohe,
                    input_mode: InputMode::Shuangpin,
                    ..
                }
            ));
        }
        let reply = dispatch_with(&mut engine, character(5, '.'), &next);
        assert!(
            matches!(reply,Response::Update{shuangpin_scheme:SchemeId::Ms2003,commit:Some(text),..} if text=="你好。")
        );
        for (index, ch) in "bzj;".char_indices() {
            dispatch_with(&mut engine, character(index as u64 + 6, ch), &next);
        }
        let reply = dispatch_with(&mut engine, character(10, '!'), &next);
        assert!(matches!(reply,Response::Update{commit:Some(text),..} if text=="北京！"));
    }

    #[test]
    fn group_changes_are_visible_to_the_tip_at_a_composition_boundary() {
        let previous = Store::default();
        let next = Store::configured(Settings {
            page_comma_period: true,
            ..Settings::default()
        });
        let mut engine = Engine::pinyin();
        dispatch_with(&mut engine, character(1, 's'), &previous);
        for (id, c) in [(2, 'h'), (3, 'i')] {
            let response = dispatch_with(&mut engine, character(id, c), &next);
            assert!(matches!(
                response,
                Response::Update {
                    page_comma_period: false,
                    ..
                }
            ));
        }
        assert!(matches!(
            dispatch_with(&mut engine, character(4, '.'), &next),
            Response::Update { commit: Some(text), page_comma_period: true, .. } if text == "是。"
        ));
        for (id, c) in [(5, 's'), (6, 'h'), (7, 'i')] {
            dispatch_with(&mut engine, character(id, c), &next);
        }
        assert!(matches!(
            dispatch_with(&mut engine, character(8, '.'), &next),
            Response::Update {
                commit: None,
                page: 1,
                page_comma_period: true,
                ..
            }
        ));
    }

    #[test]
    fn punctuation_settings_cannot_convert_a_legacy_buffer() {
        let store = Store::configured(Settings {
            full_width: true,
            auto_pair_punctuation: true,
            ..Settings::default()
        });
        let mut engine = Engine::new();
        for (i, ch) in "ab.(".chars().enumerate() {
            let reply = dispatch_with(&mut engine, character(i as u64 + 1, ch), &store);
            assert!(matches!(
                reply,
                Response::Update {
                    commit: None,
                    commit_cursor_back: 0,
                    consumed: true,
                    ..
                }
            ));
        }
        assert_eq!(engine.preedit(), "ab.(");
        dispatch_with(&mut engine, Request::StartPinyin { v: 1, id: 5 }, &store);
        let reply = dispatch_with(&mut engine, character(6, '('), &store);
        assert!(matches!(reply, Response::Update {
            commit: Some(text), commit_cursor_back: 1, ..
        } if text == "（）"));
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
