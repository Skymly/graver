//! Named-pipe transport.
//!
//! [`create_pipe`] installs an explicit DACL for the current user and rejects
//! remote clients. Do not fall back to a null descriptor: the default DACL
//! grants Everyone read access. AppContainer hosts may be unable to connect;
//! the text service returns the key instead of widening this ACL.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use graver_engine::Engine;
use graver_ipc::{FrameDecoder, ProtocolError, encode_response};
use windows::{
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
            ERROR_PIPE_NOT_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
            WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Threading::{CreateEventW, INFINITE, ResetEvent, WaitForSingleObject},
        },
    },
    core::{Error, HRESULT, PCWSTR},
};

use crate::{
    ServiceError, dispatch::dispatch_frame, security::CurrentUserPipeSecurity, settings::Store,
};

const MAX_SESSIONS: usize = 64;

#[derive(Clone, Copy)]
struct Timeouts {
    io: Duration,
    idle: Duration,
}

const TIMEOUTS: Timeouts = Timeouts {
    io: Duration::from_secs(5),
    // An established TSF session may sit between keystrokes for a long time.
    idle: Duration::from_secs(60 * 60),
};

pub fn serve_pipe(name: &str) -> Result<(), ServiceError> {
    listen(name, None)
}

pub fn serve_test_pipe(id: u32, step_ms: Option<u16>) -> Result<(), ServiceError> {
    let name = format!("{}.Test.{id}", crate::user_pipe_name()?);
    listen(&name, step_ms.map(|ms| Duration::from_millis(ms.into())))
}

fn listen(name: &str, step: Option<Duration>) -> Result<(), ServiceError> {
    let mut listener = Listener::new(name, MAX_SESSIONS)?;
    listener.test_step = step;
    let settings = Arc::new(Store::local());
    eprintln!("Graver service listening on {name}");
    loop {
        listener.serve_next(&settings, TIMEOUTS)?;
    }
}

// Each instance is either queued, accepting, or leased to exactly one session.
// In particular the first instance stays open even if there are no clients.
struct Listener<'a> {
    name: &'a str,
    idle: Receiver<Pipe>,
    recycle: SyncSender<Pipe>,
    remaining: usize,
    test_step: Option<Duration>,
}

impl<'a> Listener<'a> {
    fn new(name: &'a str, limit: usize) -> Result<Self, ServiceError> {
        assert!((1..=MAX_SESSIONS).contains(&limit));
        let (recycle, idle) = sync_channel(limit);
        recycle.send(create_pipe(name)?).unwrap();
        Ok(Self {
            name,
            idle,
            recycle,
            remaining: limit - 1,
            test_step: None,
        })
    }

    fn next_instance(&mut self) -> Pipe {
        if self.remaining == 0 {
            // The listener itself owns a sender, so this cannot disconnect.
            return self.idle.recv().unwrap();
        }
        let mut delay = Duration::from_millis(50);
        loop {
            if let Ok(pipe) = self.idle.try_recv() {
                return pipe;
            }
            match new_instance(self.name, false) {
                Ok(pipe) => {
                    self.remaining -= 1;
                    return pipe;
                }
                Err(err) => {
                    eprintln!(
                        "graver-service: creating pipe instance failed: {err}; retry in {delay:?}"
                    );
                    if let Ok(pipe) = self.idle.recv_timeout(delay) {
                        return pipe;
                    }
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
            }
        }
    }

    fn serve_next(
        &mut self,
        settings: &Arc<Store>,
        timeouts: Timeouts,
    ) -> Result<(), ServiceError> {
        let mut pipe = self.next_instance();
        connect(&mut pipe)?;
        let mut lease = Lease {
            pipe: Some(pipe),
            recycle: self.recycle.clone(),
        };
        let settings = Arc::clone(settings);
        let step = self.test_step;
        if let Err(err) = thread::Builder::new().spawn(move || {
            let pipe = lease.pipe.as_mut().unwrap();
            // Isolated test instances may advance the learning clock once per
            // frame. Pipe deadlines always use real monotonic time.
            let result = if let Some(step) = step {
                let mut now = Instant::now();
                session_with_clock(pipe, &settings, timeouts, || {
                    now += step;
                    now
                })
            } else {
                session(pipe, &settings, timeouts)
            };
            if let Err(err) = result
                && !matches!(err, ServiceError::Disconnected)
                && !matches!(err, ServiceError::Io(ref e) if e.kind() == io::ErrorKind::TimedOut)
            {
                // Protocol errors may contain part of an untrusted input frame.
                eprintln!("graver-service: client session ended unexpectedly");
            }
        }) {
            eprintln!("graver-service: starting client session failed: {err}");
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

struct Lease {
    pipe: Option<Pipe>,
    recycle: SyncSender<Pipe>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Also reclaim the slot if spawning the worker failed. No I/O is pending.
        let pipe = self.pipe.take().unwrap();
        let _ = unsafe { DisconnectNamedPipe(raw(&pipe)) };
        let _ = self.recycle.send(pipe);
    }
}

pub fn serve_pipe_once(name: &str, ready: &AtomicBool) -> Result<(), ServiceError> {
    let mut pipe = create_pipe(name)?;
    ready.store(true, Ordering::SeqCst);
    connect(&mut pipe)?;
    session(&mut pipe, &Store::default(), TIMEOUTS)
}

fn session(pipe: &mut Pipe, settings: &Store, timeouts: Timeouts) -> Result<(), ServiceError> {
    session_with_clock(pipe, settings, timeouts, Instant::now)
}

fn session_with_clock(
    pipe: &mut Pipe,
    settings: &Store,
    timeouts: Timeouts,
    mut clock: impl FnMut() -> Instant,
) -> Result<(), ServiceError> {
    let mut engine = Engine::new();
    let mut decoder = FrameDecoder::new();
    let mut buf = [0u8; 4096];
    let mut deadline = Instant::now() + timeouts.io;
    loop {
        let read = match pipe.read_some(&mut buf, deadline) {
            Ok(0) => break,
            Ok(n) => n,
            Err(ServiceError::Disconnected) => break,
            Err(err) => return Err(err),
        };
        let at_boundary = decoder.pending() == 0;
        let frames = decoder.push(&buf[..read])?;
        // A new partial frame gets one budget, not a fresh budget per byte.
        if decoder.pending() > 0 && (at_boundary || !frames.is_empty()) {
            deadline = Instant::now() + timeouts.io;
        }
        for payload in frames {
            let response = dispatch_frame(&mut engine, &payload, settings, clock())?;
            match pipe.write_all(&encode_response(&response)?, timeouts.io) {
                Ok(()) => {}
                Err(ServiceError::Disconnected) => return Ok(()),
                Err(err) => return Err(err),
            }
        }
        if decoder.pending() == 0 {
            deadline = Instant::now() + timeouts.idle;
        }
    }
    if decoder.pending() > 0 {
        return Err(ProtocolError::UnexpectedEof.into());
    }
    Ok(())
}

/// Production pipe constructor. [`serve_pipe`] and [`serve_pipe_once`] are the
/// only listeners, and both call this function. There is no null-descriptor path.
fn create_pipe(name: &str) -> Result<Pipe, ServiceError> {
    new_instance(name, true)
}

fn new_instance(name: &str, first: bool) -> Result<Pipe, ServiceError> {
    let mut security = CurrentUserPipeSecurity::for_current_user()?;
    let wide = wide_null(name);
    let attributes = security.attributes();
    // SAFETY: `wide` is NUL-terminated. `attributes` borrows `security`, which
    // outlives this call. The kernel copies the descriptor before returning.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            if first {
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED
            },
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            MAX_SESSIONS as u32,
            64 * 1024,
            64 * 1024,
            0,
            Some(&attributes),
        )
    };
    if handle.is_invalid() {
        return Err(last_error());
    }
    Pipe::new(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn connect(pipe: &mut Pipe) -> Result<(), ServiceError> {
    loop {
        match pipe.perform(Operation::Connect, None) {
            Ok(_) => return Ok(()),
            Err(ServiceError::Disconnected) => {
                // A client opened and closed before ConnectNamedPipe. Re-arm
                // this same instance without releasing ownership of the name.
                if let Err(err) = unsafe { DisconnectNamedPipe(raw(pipe)) }
                    && !is_disconnect(&err)
                {
                    return Err(ServiceError::Windows(err.to_string()));
                }
            }
            Err(err) => return Err(err),
        }
    }
}

struct Pipe {
    handle: OwnedHandle,
    event: OwnedHandle,
}

enum Operation<'a> {
    Connect,
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

impl Pipe {
    fn new(handle: OwnedHandle) -> Result<Self, ServiceError> {
        let event = unsafe { CreateEventW(None, true, false, None) }
            .map_err(|err| ServiceError::Windows(err.to_string()))?;
        Ok(Self {
            handle,
            event: unsafe { OwnedHandle::from_raw_handle(event.0) },
        })
    }

    fn read_some(&mut self, buf: &mut [u8], deadline: Instant) -> Result<usize, ServiceError> {
        self.perform(Operation::Read(buf), Some(deadline))
    }

    fn write_all(&mut self, mut data: &[u8], timeout: Duration) -> Result<(), ServiceError> {
        let deadline = Instant::now() + timeout;
        while !data.is_empty() {
            let written = self.perform(Operation::Write(data), Some(deadline))?;
            if written == 0 {
                return Err(ServiceError::Windows("pipe write made no progress".into()));
            }
            data = &data[written..];
        }
        Ok(())
    }

    fn perform(
        &mut self,
        op: Operation<'_>,
        deadline: Option<Instant>,
    ) -> Result<usize, ServiceError> {
        if deadline.is_some_and(|end| end <= Instant::now()) {
            return Err(io::Error::from(io::ErrorKind::TimedOut).into());
        }
        let handle = raw(self);
        let event = HANDLE(self.event.as_raw_handle());
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let ptr = &raw mut overlapped;
        let mut bytes = 0;
        // SAFETY: exclusive access serializes use of the manual-reset event.
        // The stack OVERLAPPED and borrowed buffers stay live until completion,
        // including when cancellation races a successful transfer.
        unsafe { ResetEvent(event) }.map_err(|err| ServiceError::Windows(err.to_string()))?;
        let started = unsafe {
            match op {
                Operation::Connect => match ConnectNamedPipe(handle, Some(ptr)) {
                    Err(err) if is_win32(&err, ERROR_PIPE_CONNECTED.0) => return Ok(0),
                    result => result,
                },
                Operation::Read(buf) => ReadFile(handle, Some(buf), None, Some(ptr)),
                Operation::Write(data) => WriteFile(handle, Some(data), None, Some(ptr)),
            }
        };
        if let Err(err) = started {
            if !is_win32(&err, ERROR_IO_PENDING.0) {
                return Err(pipe_error(err));
            }
            let ms = deadline.map_or(INFINITE, |end| {
                end.saturating_duration_since(Instant::now()).as_millis() as u32
            });
            let wait = unsafe { WaitForSingleObject(event, ms) };
            if wait != WAIT_OBJECT_0 {
                let error = if wait == WAIT_TIMEOUT {
                    io::Error::from(io::ErrorKind::TimedOut)
                } else {
                    io::Error::last_os_error()
                };
                // CancelIoEx only requests cancellation. Even ERROR_NOT_FOUND
                // can mean completion won the race; always reap before returning.
                unsafe {
                    let _ = CancelIoEx(handle, Some(ptr));
                    let _ = GetOverlappedResult(handle, ptr, &mut bytes, true);
                }
                return Err(error.into());
            }
        }
        unsafe { GetOverlappedResult(handle, ptr, &mut bytes, true) }.map_err(pipe_error)?;
        Ok(bytes as usize)
    }
}

fn pipe_error(err: Error) -> ServiceError {
    if is_disconnect(&err) {
        ServiceError::Disconnected
    } else {
        ServiceError::Windows(err.to_string())
    }
}

fn raw(pipe: &Pipe) -> HANDLE {
    HANDLE(pipe.handle.as_raw_handle())
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_error() -> ServiceError {
    ServiceError::Windows(Error::from_thread().to_string())
}

fn is_disconnect(err: &Error) -> bool {
    is_win32(err, ERROR_BROKEN_PIPE.0)
        || is_win32(err, ERROR_NO_DATA.0)
        || is_win32(err, ERROR_PIPE_NOT_CONNECTED.0)
}

fn is_win32(err: &Error, code: u32) -> bool {
    err.code() == HRESULT::from_win32(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::inspect;
    use graver_ipc::{
        KeyKindMessage, KeyMessage, PIPE_NAME, Request, Response, decode_response, encode_request,
    };
    use std::sync::atomic::AtomicU64;
    use windows::Win32::{
        Foundation::{ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE, GetLastError},
        Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, OPEN_EXISTING},
        System::Pipes::{GetNamedPipeInfo, WaitNamedPipeW},
    };

    fn unique_pipe_name(label: &str) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(
            "{}.Test.{}.{label}.{n}",
            crate::user_pipe_name().unwrap(),
            std::process::id()
        )
    }

    fn with_pinyin(settings: graver_ipc::Settings, test: impl FnOnce(&mut graver_tsf::Session)) {
        let name = unique_pipe_name("Pinyin");
        let mut pipe = create_pipe(&name).unwrap();
        let client = graver_tsf::Session::connect(&name).unwrap();
        connect(&mut pipe).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| session(&mut pipe, &Store::configured(settings), TIMEOUTS));
            let mut client = client;
            let start = client.start_pinyin().unwrap();
            assert_eq!(start.chinese_punctuation, settings.chinese_punctuation);
            assert_eq!(start.full_width, settings.full_width);
            assert_eq!(
                start.shuangpin,
                settings.input_mode == graver_ipc::InputMode::Shuangpin
            );
            assert_eq!(start.auto_pair_punctuation, settings.auto_pair_punctuation);
            assert_eq!(start.page_pgup_pgdn, settings.page_pgup_pgdn);
            assert_eq!(start.page_tab, settings.page_tab);
            assert_eq!(start.page_minus_equal, settings.page_minus_equal);
            assert_eq!(start.page_comma_period, settings.page_comma_period);
            assert_eq!(start.page_brackets, settings.page_brackets);
            assert_eq!(start.bracket_select, settings.bracket_select);
            assert_eq!(
                start.second_third_semicolon_quote,
                settings.second_third_semicolon_quote
            );
            test(&mut client);
            drop(client);
            server.join().unwrap().unwrap();
        });
    }

    fn press(
        client: &mut graver_tsf::Session,
        kind: graver_tsf::KeyKind,
    ) -> graver_tsf::CompositionUpdate {
        client
            .key(graver_tsf::KeyRequest {
                kind,
                shift: false,
                ctrl: false,
                alt: false,
            })
            .unwrap()
    }

    fn roundtrip(client: &mut Pipe, request: Request) -> Response {
        client
            .write_all(&encode_request(&request).unwrap(), TIMEOUTS.io)
            .unwrap();
        let response = read_response(client).unwrap();
        let reply = serde_json::to_value(&response).unwrap();
        assert_eq!(reply["id"], request.id());
        assert_eq!(reply["v"], request.version());
        response
    }

    #[test]
    fn migration_and_dictionary_updates_have_one_visible_boundary_per_composition() {
        use graver_ipc::{KeyKindMessage as K, KeyMessage, Settings};
        let dir = crate::settings::tests::TestDir::new();
        let store = Store::load(dir.0.join("settings-v1.json"));
        let settings = Settings {
            learn: true,
            page_size: 7,
            ..Default::default()
        };
        store.save(settings).unwrap();
        let name = unique_pipe_name("offline");
        let mut pipe = create_pipe(&name).unwrap();
        let client = wait_client(&name);
        connect(&mut pipe).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| session(&mut pipe, &store, TIMEOUTS));
            let mut client = client;
            let mut exchange = |r| roundtrip(&mut client, r);
            let Response::ConfigPackage { source, .. } =
                exchange(Request::ExportConfig { v: 1, id: 1 })
            else {
                panic!("config export failed")
            };
            let original: serde_json::Value = serde_json::from_str(&source).unwrap();
            assert_eq!(original["settings"]["learn"], true);
            assert!(original.get("frequency").is_none());
            let import = |source| Request::ImportConfig {
                v: 1,
                id: 2,
                source,
            };
            let mut broken = original.clone();
            broken["settings"]["page_brackets"] = true.into();
            assert!(matches!(
                exchange(import(broken.to_string())),
                Response::Error { .. }
            ));
            assert_eq!(store.snapshot().0, settings);
            let install = |name: &str, source: &str| Request::InstallDictionary {
                v: 1,
                id: 3,
                name: name.into(),
                source: source.into(),
            };
            assert!(matches!(
                exchange(install("../other", "nihao\t越界")),
                Response::Error { .. }
            ));
            assert!(
                matches!(exchange(install("临时","nihao\t在途\nabc\t另一个词\t12")),Response::Dictionaries{entries,..} if entries[0].count==2 && entries[0].enabled)
            );
            let Response::ConfigPackage { source, .. } = exchange(import(source)) else {
                panic!("config import failed")
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&source).unwrap()["settings"]["learn"],
                false
            );
            assert!(!store.snapshot().0.learn);
            assert!(
                matches!(exchange(Request::ListDictionaries{v:1,id:4}),Response::Dictionaries{entries,..} if entries.len()==1)
            );
            let key = |kind| Request::Key {
                v: 1,
                id: 5,
                key: KeyMessage {
                    kind,
                    shift: false,
                    ctrl: false,
                    alt: false,
                },
            };
            exchange(Request::StartPinyin { v: 1, id: 6 });
            for expected in ["在途", "你好"] {
                exchange(key(K::Char { ch: 'n' }));
                if expected == "在途" {
                    let disabled = Request::EnableDictionary {
                        v: 1,
                        id: 7,
                        name: "临时".into(),
                        enabled: false,
                    };
                    assert!(
                        matches!(exchange(disabled),Response::Dictionaries{entries,..} if !entries[0].enabled)
                    );
                }
                for ch in "ihao".chars() {
                    exchange(key(K::Char { ch }));
                }
                assert!(
                    matches!(exchange(key(K::Space)),Response::Update{commit:Some(text),..} if text==expected)
                );
            }
            assert!(
                matches!(exchange(Request::DeleteDictionary{v:1,id:8,name:"临时".into()}),Response::Dictionaries{entries,..} if entries.is_empty())
            );
            drop(client);
            server.join().unwrap().unwrap();
        });
    }

    #[test]
    fn ordered_pins_reorder_recover_and_unpin_without_changing_the_dictionary() {
        use graver_ipc::{PinnedEntry, Settings};
        let dir = crate::settings::tests::TestDir::new();
        let path = dir.0.join("settings-v1.json");
        let entries = |a: &str, b: &str| {
            [a, b]
                .into_iter()
                .map(|word| PinnedEntry {
                    code: "shi".into(),
                    word: word.into(),
                })
                .collect::<Vec<_>>()
        };
        for attempt in 0..3 {
            let store = Store::load(path.clone());
            let name = unique_pipe_name("pinning");
            let mut pipe = create_pipe(&name).unwrap();
            let client = wait_client(&name);
            connect(&mut pipe).unwrap();
            thread::scope(|scope| {
                let server = scope.spawn(|| session(&mut pipe, &store, TIMEOUTS));
                let mut client = client;
                let mut exchange = |r| roundtrip(&mut client, r);
                let save = |revision, entries| Request::SavePinned {
                    v: 1,
                    id: 2,
                    revision,
                    entries,
                };
                let get = Request::GetPinned { v: 1, id: 1 };
                let mut expected = ["是", "時"];
                if attempt == 0 {
                    assert!(matches!(
                        exchange(get),
                        Response::Pinned { revision: 0, .. }
                    ));
                    let settings = Settings {
                        traditional: true,
                        fixed_first: true,
                        ..Default::default()
                    };
                    assert!(matches!(
                        exchange(Request::SaveSettings {
                            v: 1,
                            id: 1,
                            settings
                        }),
                        Response::Settings { .. }
                    ));
                    assert!(matches!(
                        exchange(save(0, entries("事", "时"))),
                        Response::Pinned { revision: 1, .. }
                    ));
                    assert!(
                        matches!(exchange(save(0,vec![])),Response::Error{message,..} if message=="pinned:conflict")
                    );
                    assert!(matches!(
                        exchange(save(1, entries("时", "事"))),
                        Response::Pinned { revision: 2, .. }
                    ));
                    expected = ["時", "事"];
                } else if attempt == 1 {
                    assert!(
                        matches!(exchange(get),Response::Pinned{revision:2,entries:rows,..} if rows==entries("时","事"))
                    );
                    assert!(matches!(
                        exchange(save(2, vec![])),
                        Response::Pinned { revision: 3, .. }
                    ));
                } else {
                    assert!(
                        matches!(exchange(get),Response::Pinned{revision:3,entries:rows,..} if rows.is_empty())
                    );
                }
                exchange(Request::StartPinyin { v: 1, id: 3 });
                for ch in "shi".chars() {
                    let key = graver_ipc::KeyMessage {
                        kind: graver_ipc::KeyKindMessage::Char { ch },
                        ctrl: false,
                        alt: false,
                        shift: false,
                    };
                    if let Response::Update { candidates, .. } =
                        exchange(Request::Key { v: 1, id: 4, key })
                    {
                        if ch == 'i' {
                            assert_eq!(
                                candidates[..2]
                                    .iter()
                                    .map(|c| c.text.as_str())
                                    .collect::<Vec<_>>(),
                                expected
                            );
                        }
                    } else {
                        panic!("missing input update");
                    }
                }
                drop(client);
                server.join().unwrap().unwrap();
            });
        }
    }

    #[test]
    fn menu_actions_refresh_a_live_page_without_committing_preedit_or_learning() {
        use graver_tsf::{KeyKind::*, KeyRequest};
        let dir = crate::settings::tests::TestDir::new();
        let path = dir.0.join("settings-v1.json");
        let store = Store::load(path.clone());
        store
            .save(graver_ipc::Settings {
                learn: true,
                traditional: true,
                fixed_first: true,
                page_size: 3,
                ..Default::default()
            })
            .unwrap();
        let name = unique_pipe_name("Menu");
        let mut pipe = create_pipe(&name).unwrap();
        let client = graver_tsf::Session::connect(&name).unwrap();
        connect(&mut pipe).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| session(&mut pipe, &store, TIMEOUTS));
            let mut client = client;
            client.start_pinyin().unwrap();
            for ch in "shi".chars() {
                press(&mut client, Char(ch));
            }
            assert_eq!(press(&mut client, Digit(2)).commit.as_deref(), Some("時"));
            for ch in "shi".chars() {
                press(&mut client, Char(ch));
            }
            for (kind, ctrl, alt) in [
                (Pin(0), false, false),
                (Forget(4), false, false),
                (Pin(2), true, false),
                (Forget(2), false, true),
                (Unpin(2), false, false),
            ] {
                assert!(matches!(
                    client.key(KeyRequest {
                        kind,
                        ctrl,
                        alt,
                        shift: false
                    }),
                    Err(graver_tsf::ClientError::Rejected(_))
                ));
            }
            assert!(store.pinned().entries.is_empty());
            assert_eq!(store.learning.snapshot().get("时"), Some(&1));
            for (kind, first, pinned, learned) in [
                (Pin(2), "時", true, true),
                (Forget(1), "時", true, false),
                (Unpin(1), "是", false, false),
            ] {
                let reply = press(&mut client, kind);
                assert!(reply.consumed && reply.commit.is_none());
                assert_eq!(reply.preedit, "shi");
                assert_eq!(reply.cursor, 3);
                assert_eq!(reply.candidates[0], first);
                assert_eq!(
                    (reply.actions[0].pinned, reply.actions[0].learned),
                    (pinned, learned)
                );
            }
            let page = press(&mut client, PageDown);
            assert!(page.actions[1].can_pin);
            let reply = press(&mut client, Pin(2));
            assert_eq!(reply.page, 1);
            assert!(reply.commit.is_none());
            assert_eq!(press(&mut client, PageUp).candidates[0], page.candidates[1]);
            assert!(press(&mut client, Escape).preedit.is_empty());
            for ch in "v1".chars() {
                press(&mut client, Char(ch));
            }
            assert!(
                client
                    .key(KeyRequest {
                        kind: Pin(1),
                        ctrl: false,
                        alt: false,
                        shift: false
                    })
                    .is_err()
            );
            drop(client);
            server.join().unwrap().unwrap();
        });
        assert!(store.learning.snapshot().is_empty());
        assert_eq!(Store::load(path).pinned().entries, store.pinned().entries);
    }

    #[test]
    fn traditional_output_disambiguates_words_on_the_wire() {
        use graver_tsf::KeyKind::*;
        with_pinyin(
            graver_ipc::Settings {
                traditional: true,
                ..Default::default()
            },
            |client| {
                for (code, expected) in [
                    ("toufa", "頭髮"),
                    ("faxian", "發現"),
                    ("ganzao", "乾燥"),
                    ("ganhuo", "幹活"),
                    ("huanghou", "皇后"),
                    ("houmian", "後面"),
                    ("miantiao", "麵條"),
                    ("ruanjian", "軟件"),
                ] {
                    for (i, c) in code.char_indices() {
                        let update = press(client, Char(c));
                        if i + 1 == code.len() {
                            assert_eq!(update.candidates[0], expected);
                        }
                    }
                    assert_eq!(press(client, Space).commit.as_deref(), Some(expected));
                }
            },
        );
    }

    #[test]
    fn learned_backspace_crosses_the_pipe_at_an_injected_three_second_boundary() {
        use graver_tsf::KeyKind::*;
        use std::sync::atomic::AtomicU64;
        let name = unique_pipe_name("learning");
        let dir = crate::settings::tests::TestDir::new();
        let store = Store::load(dir.0.join("settings-v1.json"));
        store
            .save(graver_ipc::Settings {
                learn: true,
                traditional: true,
                ..Default::default()
            })
            .unwrap();
        let start = Instant::now();
        let millis = AtomicU64::new(0);
        let mut pipe = create_pipe(&name).unwrap();
        let client = graver_tsf::Session::connect(&name).unwrap();
        connect(&mut pipe).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                session_with_clock(&mut pipe, &store, TIMEOUTS, || {
                    start + Duration::from_millis(millis.load(Ordering::SeqCst))
                })
            });
            let mut client = client;
            assert!(client.start_pinyin().unwrap().traditional);
            for (elapsed, kind, count) in [
                (2999, Backspace, 0),
                (3000, UndoLearning, 0),
                (3001, Backspace, 1),
                (0, UndoLearning, 1),
            ] {
                for ch in "zhongguo".chars() {
                    press(&mut client, Char(ch));
                }
                let reply = press(&mut client, Space);
                assert_eq!(reply.commit.as_deref(), Some("中國"));
                assert!(reply.can_undo_learning);
                assert!(store.learning.snapshot().contains_key("中国"));
                millis.fetch_add(elapsed, Ordering::SeqCst);
                for _ in 0..2 {
                    let undone = press(&mut client, kind);
                    assert!(
                        !undone.consumed && !undone.can_undo_learning && undone.commit.is_none()
                    );
                    assert_eq!(
                        store.learning.snapshot().get("中国").copied().unwrap_or(0),
                        count
                    );
                }
            }
            drop(client);
            server.join().unwrap().unwrap();
        });
        assert_eq!(store.learning.check(false).unwrap(), 1);
        store.learning.delete("中国").unwrap();
        assert_eq!(store.learning.check(false).unwrap(), 0);
    }

    #[test]
    fn all_schemes_roundtrip_double_key_compositions_and_segment_undo() {
        use graver_ipc::{InputMode, SchemeId};
        use graver_tsf::KeyKind::*;
        for (scheme, name, code) in [
            (SchemeId::Xiaohe, "xiaohe", "nihc"),
            (SchemeId::Xiaohe, "xiaohe", "nihk"),
            (SchemeId::Ziranma, "ziranma", "nihk"),
            (SchemeId::Ms2003, "ms2003", "nihk"),
            (SchemeId::Sougou, "sougou", "nihk"),
            (SchemeId::Abc, "abc", "nihk"),
            (SchemeId::Custom, "custom", "nihc"),
        ] {
            let settings = graver_ipc::Settings {
                input_mode: InputMode::Shuangpin,
                shuangpin_scheme: scheme,
                ..Default::default()
            };
            with_pinyin(settings, |client| {
                for (index, ch) in code.char_indices() {
                    let page = press(client, Char(ch));
                    assert!(page.shuangpin);
                    assert_eq!(page.shuangpin_scheme, name);
                    assert_eq!(page.preedit, &code[..=index]);
                    if index == code.len() - 1 {
                        assert_eq!(page.candidates[0], "你好", "{name} {code}");
                    }
                }
                press(client, Digit(0));
                assert_eq!(press(client, Digit(1)).preedit, format!("你{}", &code[2..]));
                assert_eq!(press(client, Backspace).preedit, code);
                assert_eq!(press(client, Space).commit.as_deref(), Some("你好"));
                if scheme == SchemeId::Xiaohe {
                    for ch in "vsgb".chars() {
                        press(client, Char(ch));
                    }
                    assert_eq!(press(client, Space).commit.as_deref(), Some("中国"));
                }
            });
        }
    }

    #[test]
    fn shuangpin_templates_and_validate_only_do_not_change_the_custom_snapshot() {
        let name = unique_pipe_name("schemes");
        let server = serve_clients(&name, 1, 1);
        let mut pipe = wait_client(&name);
        let mut exchange = |r| roundtrip(&mut pipe, r);
        let read = |scheme| Request::GetShuangpin {
            v: 1,
            id: 1,
            scheme,
        };
        let initial = exchange(read(graver_ipc::SchemeId::Custom));
        let Response::Shuangpin {
            source,
            revision,
            recovered,
            ..
        } = exchange(read(graver_ipc::SchemeId::Ms2003))
        else {
            panic!("expected template")
        };
        assert_eq!((revision, recovered), (0, false));
        let validate = |source| Request::SaveShuangpin {
            v: 1,
            id: 2,
            source,
            revision,
            validate_only: true,
        };
        assert!(
            matches!(exchange(validate(source.clone())),Response::Shuangpin{source:result,revision:0,..} if result == source)
        );
        assert!(
            matches!(exchange(validate("initial n !".into())),Response::Error{message,..} if message.starts_with("shuangpin:invalid:"))
        );
        assert_eq!(exchange(read(graver_ipc::SchemeId::Custom)), initial);
        drop(pipe);
        server.join().unwrap();
    }

    #[test]
    fn width_and_pairing_are_known_before_the_first_key() {
        use graver_tsf::KeyKind::{Char, Digit};
        let settings = graver_ipc::Settings {
            auto_pair_punctuation: true,
            ..Default::default()
        };
        with_pinyin(settings, |client| {
            let update = press(client, Char('('));
            assert_eq!(update.commit.as_deref(), Some("（）"));
            assert_eq!(update.commit_cursor_back, 1);
            assert_eq!(press(client, Char('n')).preedit, "n");
        });
        with_pinyin(
            graver_ipc::Settings {
                full_width: true,
                ..settings
            },
            |client| {
                let text: String = (0..4)
                    .map(|n| press(client, Digit(n)).commit.unwrap())
                    .collect();
                assert_eq!(text, "０１２３");
                assert_eq!(press(client, Char('a')).commit.as_deref(), Some("ａ"));
            },
        );
        with_pinyin(
            graver_ipc::Settings {
                chinese_punctuation: false,
                ..settings
            },
            |client| {
                assert!(!press(client, Char('(')).consumed);
            },
        );
    }

    #[test]
    fn paging_panel_and_short_page_actions_cross_the_real_pipe() {
        use graver_tsf::KeyKind::*;
        let settings = graver_ipc::Settings {
            page_pgup_pgdn: false,
            page_tab: true,
            page_minus_equal: false,
            page_comma_period: true,
            page_brackets: true,
            bracket_select: false,
            second_third_semicolon_quote: true,
            ..Default::default()
        };
        with_pinyin(settings, |client| {
            for c in "shi".chars() {
                press(client, Char(c));
            }
            assert!(!press(client, PageDown).consumed);
            assert_eq!(press(client, PanelPageDown).page, 1);
            assert_eq!(press(client, PanelPageUp).page, 0);
            assert_eq!(press(client, Tab).page, 1);
            assert_eq!(press(client, Char(',')).page, 0);
            let next = press(client, Char(']'));
            assert_eq!(next.page, 1);
            assert_eq!(
                press(client, Char('\'')).commit.as_ref(),
                Some(&next.candidates[2])
            );
            for c in "iPhone".chars() {
                press(client, Char(c));
            }
            for mark in [';', '\''] {
                let update = press(client, Char(mark));
                assert_eq!(update.preedit, "iPhone");
                assert_eq!(update.candidates, ["iPhone"]);
                assert!(update.consumed && update.commit.is_none());
            }
            assert_eq!(press(client, Enter).commit.as_deref(), Some("iPhone"));
        });
    }

    #[test]
    fn granular_fuzzy_pair_and_legacy_switch_reach_the_service() {
        use graver_tsf::KeyKind::{Char, Escape};
        for (z_zh, legacy) in [(false, false), (true, false), (false, true)] {
            let settings = graver_ipc::Settings {
                fuzzy: graver_ipc::FuzzyPairs {
                    z_zh,
                    ..Default::default()
                },
                fuzzy_retroflex: legacy,
                page_size: 9,
                ..Default::default()
            };
            with_pinyin(settings, |client| {
                for (code, word, present) in [
                    ("zongguo", "中国", z_zh || legacy),
                    ("surufa", "输入法", legacy),
                ] {
                    let mut page = None;
                    for ch in code.chars() {
                        page = Some(press(client, Char(ch)));
                    }
                    assert_eq!(
                        page.unwrap().candidates.iter().any(|text| text == word),
                        present,
                        "{code}"
                    );
                    press(client, Escape);
                }
            });
        }
    }

    #[test]
    fn invalid_key_map_is_rejected_before_writing_and_the_connection_remains_usable() {
        let name = unique_pipe_name("conflict");
        let server = serve_clients(&name, 1, 1);
        let mut pipe = wait_client(&name);
        let save = Request::SaveSettings {
            v: 1,
            id: 1,
            settings: graver_ipc::Settings {
                page_brackets: true,
                ..Default::default()
            },
        };
        let mut exchange = |r| roundtrip(&mut pipe, r);
        assert!(
            matches!(exchange(save), Response::Error { id: 1, message, .. }
            if message == "方括号不能同时用于翻页和以词定字。")
        );
        assert!(matches!(exchange(Request::GetSettings { v: 1, id: 2 }),
            Response::Settings { id: 2, settings, .. } if settings == graver_ipc::Settings::default()));
        let mut invalid = serde_json::to_value(graver_ipc::Settings::default()).unwrap();
        invalid["ctrl_tab"] = "private draft".into();
        let request = serde_json::json!({"op":"save_settings", "v":1, "id":3, "settings":invalid});
        let frame = graver_ipc::encode_frame(request.to_string().as_bytes()).unwrap();
        pipe.write_all(&frame, SHORT.io).unwrap();
        assert!(
            matches!(read_response(&mut pipe).unwrap(), Response::Error { id:3, message, .. }
            if message.contains("Ctrl") && !message.contains("private draft"))
        );
        ping(&mut pipe);
        drop(pipe);
        server.join().unwrap();
    }

    const SHORT: Timeouts = Timeouts {
        io: Duration::from_millis(500),
        idle: Duration::from_secs(30),
    };

    fn serve_clients(name: &str, limit: usize, clients: usize) -> thread::JoinHandle<()> {
        let name = name.to_owned();
        thread::spawn(move || {
            let mut listener = Listener::new(&name, limit).unwrap();
            let settings = Arc::new(Store::default());
            for _ in 0..clients {
                listener.serve_next(&settings, SHORT).unwrap();
            }
            for _ in 0..limit - listener.remaining {
                listener.idle.recv_timeout(TIMEOUTS.io).unwrap();
            }
        })
    }

    fn wait_client(name: &str) -> Pipe {
        let start = Instant::now();
        loop {
            match open_client(name) {
                Ok(client) => return client,
                Err(err) if start.elapsed() >= TIMEOUTS.io => panic!("opening {name}: {err}"),
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn assert_busy(name: &str) {
        let wide = wide_null(name);
        assert!(!unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), 100) }.as_bool());
        assert_eq!(unsafe { GetLastError() }, ERROR_SEM_TIMEOUT);
    }

    #[test]
    fn open_and_close_before_connect_still_serves_the_next_client() {
        let name = unique_pipe_name("EarlyClose");
        let mut pipe = create_pipe(&name).unwrap();
        drop(open_client(&name).unwrap());
        let server = thread::spawn(move || {
            connect(&mut pipe)?;
            session(&mut pipe, &Store::default(), TIMEOUTS)
        });

        let mut client = wait_client(&name);
        ping(&mut client);
        drop(client);
        server.join().unwrap().unwrap();
    }

    #[test]
    fn listener_retries_after_transient_instance_exhaustion() {
        let name = unique_pipe_name("InstanceRetry");
        let server_name = name.clone();
        let (tx, rx) = sync_channel(1);
        let server = thread::spawn(move || {
            let mut listener = Listener::new(&server_name, 2).unwrap();
            let settings = Arc::new(Store::default());
            let mut active = open_client(&server_name).unwrap();
            listener.serve_next(&settings, SHORT).unwrap();
            ping(&mut active);

            // Force the OS limit independently of the listener's own budget.
            let occupied: Vec<_> = (1..MAX_SESSIONS)
                .map(|_| new_instance(&server_name, false).unwrap())
                .collect();
            assert!(new_instance(&server_name, false).is_err());
            tx.send(occupied).unwrap();
            listener.serve_next(&settings, SHORT).unwrap();
            ping(&mut active);
        });
        let occupied = rx.recv_timeout(TIMEOUTS.io).unwrap();
        thread::sleep(Duration::from_millis(100));
        drop(occupied);
        ping(&mut wait_client(&name));
        server.join().unwrap();
    }

    #[test]
    fn full_listener_reclaims_silent_client_but_keeps_idle_tsf_session() {
        let name = unique_pipe_name("Capacity");
        let server = serve_clients(&name, 2, 3);
        let mut active = wait_client(&name);
        ping(&mut active);
        let mut silent = wait_client(&name);
        let mut max = 0;
        unsafe { GetNamedPipeInfo(raw(&active), None, None, None, Some(&mut max)) }.unwrap();
        assert_eq!(max, MAX_SESSIONS as u32);
        assert_busy(&name);
        assert!(
            create_pipe(&name).is_err(),
            "lost first-instance protection"
        );

        // Keep both client handles open: only the service can free a slot.
        let mut replacement = wait_client(&name);
        ping(&mut replacement);
        ping(&mut active);
        assert!(matches!(
            silent.read_some(&mut [0], Instant::now() + SHORT.io),
            Err(ServiceError::Disconnected)
        ));
        drop((active, replacement));
        server.join().unwrap();
    }

    #[test]
    fn partial_frame_deadline_is_not_extended_by_trickling_bytes() {
        let name = unique_pipe_name("Trickle");
        let server = serve_clients(&name, 1, 2);
        let mut slow = wait_client(&name);
        let mut frame = encode_request(&Request::Ping { v: 1, id: 1 }).unwrap();
        frame.push(255); // Start a second frame in the same write as the ping.
        slow.write_all(&frame, TIMEOUTS.io).unwrap();
        assert!(matches!(
            read_response(&mut slow).unwrap(),
            Response::Pong { .. }
        ));
        for _ in 0..15 {
            thread::sleep(SHORT.io / 5);
            match slow.write_all(&[0], TIMEOUTS.io) {
                Ok(()) => continue,
                Err(ServiceError::Disconnected) => break,
                Err(err) => panic!("unexpected write failure: {err}"),
            }
        }
        assert!(matches!(
            slow.write_all(&[0], TIMEOUTS.io),
            Err(ServiceError::Disconnected)
        ));
        ping(&mut wait_client(&name));
        server.join().unwrap();
    }

    #[test]
    fn client_not_reading_responses_releases_its_slot() {
        let name = unique_pipe_name("NoRead");
        let server = serve_clients(&name, 1, 2);
        let mut blocked = wait_client(&name);
        ping(&mut blocked);
        // Requests fit in the input buffer, but the replies exceed the output
        // buffer. Leave the client open and never read those replies.
        let request = encode_request(&Request::GetSettings { v: 1, id: 2 }).unwrap();
        let requests = request.repeat(1024);
        assert!(requests.len() < 64 * 1024);
        blocked.write_all(&requests, TIMEOUTS.io).unwrap();
        assert_busy(&name);
        ping(&mut wait_client(&name));
        server.join().unwrap();
    }

    #[test]
    fn ping_over_named_pipe() {
        let name = unique_pipe_name("Ping");
        assert_ne!(name, PIPE_NAME);
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| serve_pipe_once(&name, &ready));
            let start = Instant::now();
            while !ready.load(Ordering::SeqCst) {
                if server.is_finished() {
                    panic!("server exited before listening: {:?}", server.join());
                }
                if start.elapsed() > Duration::from_secs(5) {
                    panic!("timed out waiting for {name}");
                }
                thread::sleep(Duration::from_millis(10));
            }

            let response = client_exchange(&name, &Request::Ping { v: 1, id: 1 }).unwrap();
            server.join().unwrap().unwrap();
            assert!(matches!(response, Response::Pong { id: 1, .. }));
        });
    }

    #[test]
    fn key_over_named_pipe_reaches_the_engine() {
        let name = unique_pipe_name("Key");
        assert_ne!(name, PIPE_NAME);
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| serve_pipe_once(&name, &ready));
            let start = Instant::now();
            while !ready.load(Ordering::SeqCst) {
                if server.is_finished() {
                    panic!("server exited before listening: {:?}", server.join());
                }
                if start.elapsed() > Duration::from_secs(5) {
                    panic!("timed out waiting for {name}");
                }
                thread::sleep(Duration::from_millis(10));
            }

            let response = client_exchange(
                &name,
                &Request::Key {
                    v: 1,
                    id: 2,
                    key: KeyMessage {
                        kind: KeyKindMessage::Char { ch: 'q' },
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            )
            .unwrap();
            server.join().unwrap().unwrap();
            match response {
                Response::Update {
                    preedit,
                    consumed,
                    commit,
                    candidates,
                    ..
                } => {
                    assert_eq!(preedit, "q");
                    assert!(consumed);
                    assert!(commit.is_none());
                    assert!(candidates.is_empty());
                }
                other => panic!("unexpected response: {other:?}"),
            }
        });
    }

    #[test]
    fn production_pipe_dacl_allows_only_the_current_user() {
        let name = unique_pipe_name("Acl");
        assert_ne!(name, PIPE_NAME);
        assert!(name.starts_with(r"\\.\pipe\Graver."));
        // Same constructor the production listener calls. No graver-service process.
        let pipe = create_pipe(&name).unwrap();
        let dacl = inspect::read_allow_entries(raw(&pipe)).unwrap();
        let user = inspect::current_user_sid_bytes().unwrap();
        assert!(
            !dacl.allow.is_empty(),
            "DACL does not allow the current user"
        );
        assert!(
            dacl.allow.iter().all(|sid| inspect::sid_equal(sid, &user)),
            "allow list is not only the current user: {:?}",
            dacl.allow_strings
        );

        let forbidden = inspect::forbidden_sids().unwrap();
        for entry in &forbidden {
            assert_eq!(
                inspect::sid_string(&entry.bytes).unwrap(),
                entry.string_sid,
                "{} well-known SID did not match {}",
                entry.label,
                entry.string_sid
            );
            assert!(
                dacl.allow
                    .iter()
                    .all(|allow| !inspect::sid_equal(allow, &entry.bytes)),
                "{} ({}) is in the allow list: {:?}",
                entry.label,
                entry.string_sid,
                dacl.allow_strings
            );
            assert!(
                !dacl.allow_strings.iter().any(|got| got == entry.string_sid),
                "{} ({}) string is in the allow list: {:?}",
                entry.label,
                entry.string_sid,
                dacl.allow_strings
            );
        }

        let mut flags = PIPE_TYPE_BYTE;
        // SAFETY: `pipe` is a live named-pipe handle created by `create_pipe`.
        unsafe {
            GetNamedPipeInfo(raw(&pipe), Some(&mut flags), None, None, None).unwrap();
        }
        assert!(
            flags.contains(PIPE_REJECT_REMOTE_CLIENTS),
            "PIPE_REJECT_REMOTE_CLIENTS missing from {flags:?}"
        );

        // Same-user client can open the restricted pipe. Close both handles here.
        let client = open_client(&name).unwrap();
        drop(client);
        drop(pipe);
    }

    #[test]
    fn handwritten_key_frame_reaches_the_engine() {
        let name = unique_pipe_name("Golden");
        assert_ne!(name, PIPE_NAME);
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| serve_pipe_once(&name, &ready));
            let start = Instant::now();
            while !ready.load(Ordering::SeqCst) {
                if server.is_finished() {
                    panic!("server exited before listening: {:?}", server.join());
                }
                if start.elapsed() > Duration::from_secs(5) {
                    panic!("timed out waiting for {name}");
                }
                thread::sleep(Duration::from_millis(10));
            }

            let payload = br#"{"op":"key","v":1,"id":4,"key":{"kind":"char","ch":"a","shift":false,"ctrl":false,"alt":false}}"#;
            let response = exchange_payload(&name, payload).unwrap();
            server.join().unwrap().unwrap();
            match response {
                Response::Update {
                    id,
                    preedit,
                    consumed,
                    commit,
                    ..
                } => {
                    assert_eq!(id, 4);
                    assert_eq!(preedit, "a");
                    assert!(consumed);
                    assert!(commit.is_none());
                }
                other => panic!("unexpected response: {other:?}"),
            }
        });
    }

    #[test]
    fn settings_probe_frame_still_reaches_the_listener() {
        let name = unique_pipe_name("Probe");
        assert_ne!(name, PIPE_NAME);
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| serve_pipe_once(&name, &ready));
            let start = Instant::now();
            while !ready.load(Ordering::SeqCst) {
                if server.is_finished() {
                    panic!("server exited before listening: {:?}", server.join());
                }
                if start.elapsed() > Duration::from_secs(5) {
                    panic!("timed out waiting for {name}");
                }
                thread::sleep(Duration::from_millis(10));
            }

            let response = exchange_payload(&name, br#"{"v":1,"id":1,"op":"ping"}"#).unwrap();
            server.join().unwrap().unwrap();
            assert!(matches!(response, Response::Pong { id: 1, .. }));
        });
    }
    fn open_client(name: &str) -> Result<Pipe, ServiceError> {
        let wide = wide_null(name);
        // SAFETY: `wide` is NUL-terminated. The returned handle is owned by the caller.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|err| ServiceError::Windows(err.to_string()))?;
        Pipe::new(unsafe { OwnedHandle::from_raw_handle(handle.0) })
    }

    fn ping(pipe: &mut Pipe) {
        let frame = encode_request(&Request::Ping { v: 1, id: 7 }).unwrap();
        pipe.write_all(&frame, TIMEOUTS.io).unwrap();
        assert!(matches!(
            read_response(pipe).unwrap(),
            Response::Pong { id: 7, .. }
        ));
    }

    fn client_exchange(name: &str, request: &Request) -> Result<Response, ServiceError> {
        let mut pipe = open_client(name)?;
        pipe.write_all(&encode_request(request)?, TIMEOUTS.io)?;
        read_response(&mut pipe)
    }

    fn exchange_payload(name: &str, payload: &[u8]) -> Result<Response, ServiceError> {
        let mut frame = Vec::with_capacity(4 + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        let mut pipe = open_client(name)?;
        pipe.write_all(&frame, TIMEOUTS.io)?;
        read_response(&mut pipe)
    }
    fn read_response(pipe: &mut Pipe) -> Result<Response, ServiceError> {
        let mut decoder = FrameDecoder::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + TIMEOUTS.io;
        loop {
            let read = pipe.read_some(&mut buf, deadline)?;
            if read == 0 {
                return Err(ProtocolError::UnexpectedEof.into());
            }
            if let Some(payload) = decoder.push(&buf[..read])?.into_iter().next() {
                return decode_response(&payload).map_err(Into::into);
            }
        }
    }
}
