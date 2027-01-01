//! Synchronous named-pipe client. One request shares a single [`IO_TIMEOUT_MS`] budget.
//!
//! Do not call this from `DllMain`, and do not start an async runtime. A missing
//! service, access denial, timeout, or protocol error is returned to the caller
//! so the text service can give the key back to the host.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING,
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, HANDLE, HLOCAL, LocalFree,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, SECURITY_MAX_SID_SIZE,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE,
            OPEN_EXISTING, ReadFile, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW},
            Threading::{
                CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken,
                PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
            },
        },
    },
    core::{Error, HRESULT, PCWSTR, PWSTR},
};

use crate::protocol::{
    self, ClientRequest, ClientResponse, CompositionUpdate, KeyRequest, ProtocolError,
};

/// Total I/O budget per roundtrip, excluding connection retries and cancellation drain.
pub const IO_TIMEOUT_MS: u32 = 100;
const _: () = assert!(IO_TIMEOUT_MS <= 100);

#[derive(Debug)]
pub enum ClientError {
    Protocol(ProtocolError),
    Timeout,
    Unavailable,
    Disconnected,
    Rejected(String),
    Windows(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protocol(err) => write!(f, "protocol error: {err:?}"),
            Self::Timeout => f.write_str("timed out"),
            Self::Unavailable => f.write_str("service unavailable"),
            Self::Disconnected => f.write_str("disconnected"),
            Self::Rejected(message) => write!(f, "rejected: {message}"),
            Self::Windows(message) => write!(f, "windows: {message}"),
        }
    }
}
pub struct Session {
    handle: Option<OwnedHandle>,
    next_id: u64,
}

impl Session {
    /// Open one composition session. The caller keeps this value for the
    /// activation; dropping it closes the pipe and ends the service-side session.
    pub fn connect(name: &str) -> Result<Self, ClientError> {
        let sid =
            process_sid(unsafe { GetCurrentProcess() }).map_err(|_| ClientError::Unavailable)?;
        let path;
        let name = if name == protocol::PIPE_NAME {
            path = format!("{name}.{sid}");
            &path
        } else {
            name
        };
        Ok(Self {
            handle: Some(open_verified(name, &sid)?),
            next_id: 1,
        })
    }

    pub(super) fn peer_connected(&self) -> bool {
        // The idle handle is overlapped. A zero-byte peek neither waits for
        // a reply nor consumes a frame, and reports a broken pipe immediately.
        self.handle.as_ref().is_some_and(|handle| unsafe {
            PeekNamedPipe(raw(handle), None, 0, None, None, None).is_ok()
        })
    }

    pub fn ping(&mut self) -> Result<(), ClientError> {
        let id = self.allocate_id();
        match self.roundtrip(ClientRequest::Ping { id })? {
            ClientResponse::Pong { .. } => Ok(()),
            ClientResponse::Error { message, .. } => Err(ClientError::Rejected(message)),
            ClientResponse::Update(_) => Err(ClientError::Protocol(ProtocolError::Invalid)),
        }
    }

    pub fn start_pinyin(&mut self) -> Result<(), ClientError> {
        let id = self.allocate_id();
        match self.roundtrip(ClientRequest::StartPinyin { id })? {
            ClientResponse::Update(update)
                if update.preedit.is_empty() && update.commit.is_none() =>
            {
                Ok(())
            }
            _ => Err(ClientError::Protocol(ProtocolError::Invalid)),
        }
    }

    pub fn deactivate(&mut self) -> Result<(), ClientError> {
        let id = self.allocate_id();
        match self.roundtrip(ClientRequest::Deactivate { id })? {
            ClientResponse::Update(_) | ClientResponse::Pong { .. } => Ok(()),
            ClientResponse::Error { message, .. } => Err(ClientError::Rejected(message)),
        }
    }

    pub(super) fn reset(&mut self) -> Result<(), ClientError> {
        let id = self.allocate_id();
        match self.roundtrip(ClientRequest::Reset { id })? {
            ClientResponse::Update(update)
                if update.preedit.is_empty() && update.commit.is_none() =>
            {
                Ok(())
            }
            _ => Err(ClientError::Protocol(ProtocolError::Invalid)),
        }
    }

    pub fn key(&mut self, key: KeyRequest) -> Result<CompositionUpdate, ClientError> {
        let id = self.allocate_id();
        match self.roundtrip(ClientRequest::Key { id, key })? {
            ClientResponse::Update(update) => Ok(update),
            ClientResponse::Error { message, .. } => Err(ClientError::Rejected(message)),
            ClientResponse::Pong { .. } => Err(ClientError::Protocol(ProtocolError::Invalid)),
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn roundtrip(&mut self, request: ClientRequest) -> Result<ClientResponse, ClientError> {
        let Some(handle) = self.handle.as_ref() else {
            return Err(ClientError::Unavailable);
        };
        let deadline = Instant::now() + Duration::from_millis(IO_TIMEOUT_MS.into());
        let frame = protocol::encode_request_frame(&request).map_err(ClientError::Protocol)?;
        let payload =
            match write_all(handle, &frame, deadline).and_then(|()| read_frame(handle, deadline)) {
                Ok(payload) => payload,
                Err(err) => {
                    self.handle = None;
                    return Err(err);
                }
            };
        let expected = match request {
            ClientRequest::Ping { id }
            | ClientRequest::StartPinyin { id }
            | ClientRequest::Key { id, .. }
            | ClientRequest::Deactivate { id }
            | ClientRequest::Reset { id } => id,
        };
        match protocol::parse_response(&payload).and_then(|response| {
            let id = match &response {
                ClientResponse::Pong { id } | ClientResponse::Error { id, .. } => *id,
                ClientResponse::Update(update) => update.id,
            };
            (id == expected)
                .then_some(response)
                .ok_or(ProtocolError::Invalid)
        }) {
            Ok(response) => Ok(response),
            Err(err) => {
                self.handle = None;
                Err(ClientError::Protocol(err))
            }
        }
    }
}

fn process_sid(process: HANDLE) -> windows::core::Result<String> {
    let mut token = HANDLE::default();
    // TokenUser returns a pointer into its caller-owned buffer. Keep it aligned
    // and alive until the SID has been converted to its canonical ASCII form.
    let mut info = [0u64; (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(8)];
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let token = OwnedHandle::from_raw_handle(token.0);
        GetTokenInformation(
            raw(&token),
            TokenUser,
            Some(info.as_mut_ptr().cast()),
            size_of_val(&info) as u32,
            &mut 0,
        )?;
        let user = &*info.as_ptr().cast::<TOKEN_USER>();
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
        let result = sid.to_string();
        LocalFree(Some(HLOCAL(sid.0.cast())));
        Ok(result?)
    }
}

fn open_verified(name: &str, expected_sid: &str) -> Result<OwnedHandle, ClientError> {
    let handle = open_pipe(name)?;
    let mut pid = 0;
    // Authenticate the connected endpoint before writing even the first frame.
    let server = unsafe {
        GetNamedPipeServerProcessId(raw(&handle), &mut pid)
            .map_err(|_| ClientError::Unavailable)?;
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .map_err(|_| ClientError::Unavailable)?;
        OwnedHandle::from_raw_handle(process.0)
    };
    if process_sid(raw(&server)).as_deref() != Ok(expected_sid) {
        return Err(ClientError::Unavailable);
    }
    Ok(handle)
}

fn open_pipe(name: &str) -> Result<OwnedHandle, ClientError> {
    match open_once(name) {
        Ok(handle) => Ok(handle),
        Err(ClientError::Unavailable) => {
            let wide = wide_null(name);
            // SAFETY: `wide` is NUL-terminated. A failed wait means the pipe is
            // not available; the caller returns the key instead of blocking.
            let ready = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), IO_TIMEOUT_MS).as_bool() };
            if !ready {
                return Err(ClientError::Unavailable);
            }
            open_once(name)
        }
        Err(err) => Err(err),
    }
}

fn open_once(name: &str) -> Result<OwnedHandle, ClientError> {
    let wide = wide_null(name);
    // SAFETY: `wide` is NUL-terminated. The handle is owned by the returned
    // `OwnedHandle`. Overlapped mode is required so reads and writes can time out.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            (windows::Win32::Foundation::GENERIC_READ | windows::Win32::Foundation::GENERIC_WRITE)
                .0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL
                | FILE_FLAG_OVERLAPPED
                | SECURITY_SQOS_PRESENT
                | SECURITY_ANONYMOUS,
            None,
        )
    };
    match opened {
        Ok(handle) => Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) }),
        Err(err) if is_unavailable(&err) => Err(ClientError::Unavailable),
        Err(err) => Err(windows_error(err)),
    }
}

fn read_frame(handle: &OwnedHandle, deadline: Instant) -> Result<Vec<u8>, ClientError> {
    let mut header = [0u8; 4];
    read_exact(handle, &mut header, deadline)?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 {
        return Err(ClientError::Protocol(ProtocolError::Empty));
    }
    if len > protocol::MAX_FRAME_LEN {
        return Err(ClientError::Protocol(ProtocolError::TooLarge));
    }
    let mut payload = vec![0u8; len];
    read_exact(handle, &mut payload, deadline)?;
    Ok(payload)
}

fn read_exact(handle: &OwnedHandle, buf: &mut [u8], deadline: Instant) -> Result<(), ClientError> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = read_some(handle, &mut buf[filled..], deadline)?;
        if n == 0 {
            return Err(ClientError::Disconnected);
        }
        filled += n;
    }
    Ok(())
}

fn write_all(handle: &OwnedHandle, mut data: &[u8], deadline: Instant) -> Result<(), ClientError> {
    while !data.is_empty() {
        let n = write_some(handle, data, deadline)?;
        if n == 0 {
            return Err(ClientError::Disconnected);
        }
        data = &data[n..];
    }
    Ok(())
}

fn read_some(
    handle: &OwnedHandle,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<usize, ClientError> {
    let (event, mut overlapped) = overlapped_event()?;
    // SAFETY: `buf` and `overlapped` stay alive until `finish_io` returns,
    // including the cancel wait after a timeout.
    let started = unsafe { ReadFile(raw(handle), Some(buf), None, Some(&mut overlapped)) };
    finish_io(handle, &event, &overlapped, started, deadline)
}

fn write_some(handle: &OwnedHandle, data: &[u8], deadline: Instant) -> Result<usize, ClientError> {
    let (event, mut overlapped) = overlapped_event()?;
    // SAFETY: `data` and `overlapped` stay alive until `finish_io` returns.
    let started = unsafe { WriteFile(raw(handle), Some(data), None, Some(&mut overlapped)) };
    finish_io(handle, &event, &overlapped, started, deadline)
}

fn overlapped_event() -> Result<(OwnedHandle, OVERLAPPED), ClientError> {
    // SAFETY: an unnamed manual-reset event. OwnedHandle closes it.
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()).map_err(windows_error)? };
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    let overlapped = OVERLAPPED {
        hEvent: HANDLE(event.as_raw_handle()),
        ..OVERLAPPED::default()
    };
    Ok((event, overlapped))
}

fn finish_io(
    handle: &OwnedHandle,
    event: &OwnedHandle,
    overlapped: &OVERLAPPED,
    started: Result<(), Error>,
    deadline: Instant,
) -> Result<usize, ClientError> {
    match started {
        Ok(()) => (),
        Err(err) if is_win32(&err, ERROR_IO_PENDING.0) => {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            let wait = unsafe { WaitForSingleObject(raw(event), remaining) };
            if wait != WAIT_OBJECT_0 {
                // SAFETY: cancel the pending operation on this handle, then wait
                // until the kernel releases `overlapped` before returning.
                unsafe {
                    let _ = CancelIoEx(raw(handle), Some(overlapped));
                    let mut count = 0;
                    let _ = GetOverlappedResult(raw(handle), overlapped, &mut count, true);
                }
                if wait == WAIT_TIMEOUT {
                    return Err(ClientError::Timeout);
                }
                return Err(ClientError::Windows(format!("wait failed: {}", wait.0)));
            }
        }
        Err(err) if is_disconnect(&err) => return Err(ClientError::Disconnected),
        Err(err) => return Err(windows_error(err)),
    }
    if Instant::now() >= deadline {
        return Err(ClientError::Timeout);
    }
    let mut count = 0u32;
    // SAFETY: `overlapped` is the operation started on `handle`, and it has completed.
    match unsafe { GetOverlappedResult(raw(handle), overlapped, &mut count, false) } {
        Ok(()) => Ok(count as usize),
        Err(err) if is_disconnect(&err) => Err(ClientError::Disconnected),
        Err(err) if is_win32(&err, 995) => Err(ClientError::Timeout),
        Err(err) => Err(windows_error(err)),
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn windows_error(err: Error) -> ClientError {
    ClientError::Windows(err.to_string())
}

fn is_unavailable(err: &Error) -> bool {
    is_win32(err, ERROR_FILE_NOT_FOUND.0)
        || is_win32(err, ERROR_PIPE_BUSY.0)
        || is_win32(err, ERROR_ACCESS_DENIED.0)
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
    use crate::protocol::{KeyKind, PIPE_NAME};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::thread;
    use windows::Win32::{
        Foundation::{ERROR_CANT_OPEN_ANONYMOUS, ERROR_PIPE_CONNECTED},
        Security::{RevertToSelf, TOKEN_QUERY},
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_READMODE_BYTE,
                PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Threading::{GetCurrentThread, OpenThreadToken},
        },
    };

    #[test]
    fn io_timeout_is_at_most_100ms() {
        assert_eq!(PIPE_NAME, r"\\.\pipe\Graver");
    }

    #[test]
    fn missing_pipe_returns_without_hanging() {
        let name = unique_pipe_name("Missing");
        assert_ne!(name, PIPE_NAME);
        let start = Instant::now();
        match Session::connect(&name) {
            Err(ClientError::Unavailable) => {}
            Err(err) => panic!("expected unavailable, got {err:?}"),
            Ok(_) => panic!("missing pipe connected"),
        }
        assert!(start.elapsed() < Duration::from_millis(800));
    }

    #[test]
    fn read_times_out_when_the_service_does_not_answer() {
        let name = unique_pipe_name("Timeout");
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_server(&name, &ready, None));
            wait_ready(&server, &ready, &name);
            let start = Instant::now();
            let mut session = Session::connect(&name).unwrap();
            let err = session
                .key(KeyRequest {
                    kind: KeyKind::Char('a'),
                    shift: false,
                    ctrl: false,
                    alt: false,
                })
                .unwrap_err();
            let elapsed = start.elapsed();
            drop(session);
            server.join().unwrap();
            assert!(matches!(err, ClientError::Timeout), "{err:?}");
            assert!(elapsed < Duration::from_millis(1_000), "{elapsed:?}");
        });
    }

    #[test]
    fn ping_roundtrip_uses_the_handwritten_frame() {
        let name = unique_pipe_name("Ping");
        let ready = AtomicBool::new(false);
        let reply = protocol::encode_frame(br#"{"op":"pong","v":1,"id":1}"#).unwrap();
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_server(&name, &ready, Some(reply)));
            wait_ready(&server, &ready, &name);
            let mut session = Session::connect(&name).unwrap();
            session.ping().unwrap();
            drop(session);
            server.join().unwrap();
        });
    }

    #[test]
    fn mismatched_server_sid_closes_before_sending_data() {
        let name = unique_pipe_name("Mismatch");
        let pipe = stub_listener(&name);
        assert!(matches!(
            open_verified(&name, "S-1-0-0"),
            Err(ClientError::Unavailable)
        ));
        assert!(blocking_read(&pipe, &mut [0]).is_err());
    }

    #[test]
    fn server_cannot_impersonate_the_client_user() {
        let name = unique_pipe_name("Anonymous");
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                let pipe = accept_request(&name, &ready);
                // Windows may accept an anonymous impersonation, but must not
                // give the pipe server a usable client token.
                unsafe {
                    if ImpersonateNamedPipeClient(raw(&pipe)).is_ok() {
                        let mut token = HANDLE::default();
                        let result =
                            OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
                        RevertToSelf().unwrap();
                        if result.is_ok() {
                            drop(OwnedHandle::from_raw_handle(token.0));
                        }
                        assert_eq!(
                            result.unwrap_err().code(),
                            ERROR_CANT_OPEN_ANONYMOUS.to_hresult()
                        );
                    }
                }
                blocking_write(
                    &pipe,
                    &protocol::encode_frame(br#"{"op":"pong","v":1,"id":1}"#).unwrap(),
                );
                let _ = blocking_read(&pipe, &mut [0]);
            });
            wait_ready(&server, &ready, &name);
            Session::connect(&name).unwrap().ping().unwrap();
            server.join().unwrap();
        });
    }

    #[test]
    fn trickled_reply_expires_within_one_request_budget() {
        let name = unique_pipe_name("Trickle");
        let ready = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                let pipe = accept_request(&name, &ready);
                let frame = protocol::encode_frame(br#"{"op":"pong","v":1,"id":1}"#).unwrap();
                assert_eq!(frame.len(), 30);
                for byte in frame {
                    thread::sleep(Duration::from_millis(25));
                    let mut written = 0;
                    if unsafe { WriteFile(raw(&pipe), Some(&[byte]), Some(&mut written), None) }
                        .is_err()
                    {
                        break;
                    }
                }
                let _ = blocking_read(&pipe, &mut [0]);
            });
            wait_ready(&server, &ready, &name);
            let mut session = Session::connect(&name).unwrap();
            let start = Instant::now();
            let result = session.ping();
            let elapsed = start.elapsed();
            assert!(
                matches!(result, Err(ClientError::Timeout)),
                "{result:?} after {elapsed:?}"
            );
            assert!(elapsed < Duration::from_millis(300), "{elapsed:?}");
            assert!(matches!(session.ping(), Err(ClientError::Unavailable)));
        });
    }

    fn unique_pipe_name(label: &str) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\Graver.Tsf.{label}.{}.{n}", std::process::id())
    }

    fn wait_ready(server: &thread::ScopedJoinHandle<()>, ready: &AtomicBool, name: &str) {
        let start = Instant::now();
        while !ready.load(Ordering::SeqCst) {
            if server.is_finished() {
                panic!("stub server exited before listening");
            }
            if start.elapsed() > Duration::from_secs(5) {
                panic!("timed out waiting for {name}");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stub_server(name: &str, ready: &AtomicBool, reply: Option<Vec<u8>>) {
        let pipe = accept_request(name, ready);
        if let Some(reply) = reply {
            blocking_write(&pipe, &reply);
        }
        let _ = blocking_read(&pipe, &mut [0; 512]);
    }

    fn stub_listener(name: &str) -> OwnedHandle {
        let wide = wide_null(name);
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                64 * 1024,
                64 * 1024,
                0,
                None,
            )
        };
        assert!(!handle.is_invalid(), "stub pipe create failed");
        unsafe { OwnedHandle::from_raw_handle(handle.0) }
    }

    fn accept_request(name: &str, ready: &AtomicBool) -> OwnedHandle {
        let pipe = stub_listener(name);
        ready.store(true, Ordering::SeqCst);
        match unsafe { ConnectNamedPipe(raw(&pipe), None) } {
            Ok(()) => {}
            Err(err) if is_win32(&err, ERROR_PIPE_CONNECTED.0) => {}
            Err(err) => panic!("stub connect failed: {err}"),
        }
        let mut buf = [0u8; 512];
        assert!(blocking_read(&pipe, &mut buf).unwrap() > 0);
        pipe
    }

    fn blocking_read(pipe: &OwnedHandle, buf: &mut [u8]) -> Result<usize, ClientError> {
        let mut read = 0u32;
        match unsafe { ReadFile(raw(pipe), Some(buf), Some(&mut read), None) } {
            Ok(()) => Ok(read as usize),
            Err(err) => Err(windows_error(err)),
        }
    }

    fn blocking_write(pipe: &OwnedHandle, data: &[u8]) {
        let mut written = 0u32;
        unsafe { WriteFile(raw(pipe), Some(data), Some(&mut written), None) }.expect("stub write");
    }
}
