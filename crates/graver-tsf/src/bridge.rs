//! Only owned frames and a notification HWND cross the apartment boundary.
//! Each connection has at most one outstanding thread-pool callback.
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};

use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, WPARAM},
        System::{
            LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW},
            Threading::{
                FreeLibraryWhenCallbackReturns, PTP_CALLBACK_INSTANCE, TrySubmitThreadpoolCallback,
            },
        },
        UI::WindowsAndMessaging::PostMessageW,
    },
    core::PCWSTR,
};

use crate::{
    CompositionUpdate, KeyDecision, KeyKind, KeyModifiers, KeyRequest, Session, decide_key,
    panel::READY,
};

pub(super) struct Connection {
    name: String,
    session: Option<Session>,
    update: CompositionUpdate,
    reset_pending: bool,
}

impl Connection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            session: None,
            update: CompositionUpdate::default(),
            reset_pending: false,
        }
    }

    pub fn activate_session(&mut self) {
        self.session = Session::connect(&self.name).ok();
    }

    pub fn session_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn peer_connected(&self) -> bool {
        self.session.as_ref().is_some_and(Session::peer_connected)
    }

    pub fn end_session(&mut self) {
        self.session = None;
        self.update = CompositionUpdate::default();
        self.reset_pending = false;
    }

    // A language switch can end a quote even with no composition range.
    // Keep I/O off the apartment, and preserve ordering with the next key.
    pub fn reset_before_next_key(&mut self) {
        self.reset_pending = true;
    }

    pub fn handle_key(&mut self, key: KeyRequest) -> KeyDecision {
        if key.ctrl || key.alt {
            return KeyDecision::ReturnToHost;
        }
        if key.kind.menu_action() && (key.shift || !self.update.permits(key.kind)) {
            return KeyDecision::ReturnToHost;
        }
        let Some(session) = self.session.as_mut() else {
            return KeyDecision::ReturnToHost;
        };
        if std::mem::take(&mut self.reset_pending) && session.reset().is_err() {
            self.end_session();
            return KeyDecision::ReturnToHost;
        }
        match session.key(key) {
            Ok(update) if key.kind.menu_action() => {
                // Context operations are deliberately incapable of editing the
                // host even if the peer replies with an unexpected commit.
                if update.consumed
                    && update.commit.is_none()
                    && update.preedit == self.update.preedit
                    && update.cursor == self.update.cursor
                {
                    self.update = update;
                } else {
                    self.end_session();
                }
                KeyDecision::ReturnToHost
            }
            Err(crate::ClientError::Rejected(_)) if key.kind.menu_action() => {
                KeyDecision::ReturnToHost
            }
            Ok(update)
                if !update.consumed
                    && !update.preedit.is_empty()
                    && matches!(
                        key.kind,
                        KeyKind::Char(_) | KeyKind::Space | KeyKind::Digit(_)
                    ) =>
            {
                // The apartment will commit a literal for this already accepted key.
                // Never send the next queued key against the old preedit.
                match session.reset() {
                    Ok(empty) => self.update = empty,
                    Err(_) => self.end_session(),
                }
                KeyDecision::ReturnToHost
            }
            Ok(update) => {
                self.update = update;
                decide_key(
                    KeyModifiers {
                        ctrl: false,
                        alt: false,
                    },
                    Ok(self.update.clone()),
                )
            }
            Err(_) => {
                self.end_session();
                KeyDecision::ReturnToHost
            }
        }
    }

    pub fn submit(self, hwnd: HWND, key: Option<KeyRequest>) -> Option<Receiver<Reply>> {
        let (tx, rx) = mpsc::channel();
        let mut module = HMODULE::default();
        // COM can release the last object before a slow pipe operation finishes.
        // Hold an independent loader reference through the callback epilogue.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(run as *const () as *const u16),
                &mut module,
            )
            .ok()?;
            let job = Box::into_raw(Box::new(Job {
                module,
                hwnd,
                tx,
                key,
                connection: self,
            }));
            if TrySubmitThreadpoolCallback(Some(run), Some(job.cast()), None).is_err() {
                drop(Box::from_raw(job));
                let _ = FreeLibrary(module);
                return None;
            }
        }
        Some(rx)
    }
}

pub(super) struct Reply {
    pub connection: Connection,
    pub decision: Option<KeyDecision>,
    pub update: CompositionUpdate,
}

struct Job {
    module: HMODULE,
    hwnd: HWND,
    tx: Sender<Reply>,
    key: Option<KeyRequest>,
    connection: Connection,
}

unsafe extern "system" fn run(instance: PTP_CALLBACK_INSTANCE, context: *mut c_void) {
    crate::guard((), || {
        // SAFETY: submit transferred exactly one box to this callback. HWND is
        // used only to post a wakeup; no pointer or user text travels in it.
        let Job {
            module,
            hwnd,
            tx,
            key,
            mut connection,
        } = *unsafe { Box::from_raw(context.cast::<Job>()) };
        unsafe { FreeLibraryWhenCallbackReturns(instance, module) };
        // Wake the apartment even on panic so it can finish an accepted key
        // and discard the interrupted session rather than wait forever.
        let decision = crate::guard(None, || {
            Some(if let Some(key) = key {
                Some(connection.handle_key(key))
            } else {
                connection.activate_session();
                if let Some(session) = &mut connection.session {
                    match session.start_pinyin() {
                        Ok(update) => connection.update = update,
                        Err(_) => connection.end_session(),
                    }
                }
                None
            })
        })
        .unwrap_or_else(|| {
            connection.end_session();
            key.map(|_| KeyDecision::ReturnToHost)
        });
        let update = std::mem::take(&mut connection.update);
        if tx
            .send(Reply {
                connection,
                decision,
                update,
            })
            .is_ok()
        {
            unsafe {
                let _ = PostMessageW(Some(hwnd), READY, WPARAM(0), LPARAM(0));
            }
        }
    });
}
