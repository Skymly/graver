//! TSF objects and the candidate window never leave the activating apartment.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, LPARAM, RECT, WPARAM},
        UI::{
            Input::KeyboardAndMouse::{
                GetKeyState, GetKeyboardState, ToUnicode, VK_BACK, VK_CAPITAL, VK_CONTROL,
                VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_OEM_1,
                VK_OEM_4, VK_OEM_6, VK_OEM_7, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN,
                VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_UP,
            },
            TextServices::{
                ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
                ITfContextComposition, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
                ITfInsertAtSelection, ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr,
                ITfRange, ITfSource, ITfTextInputProcessor, ITfTextInputProcessor_Impl,
                ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfThreadMgr,
                ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl, TF_AE_NONE, TF_ANCHOR_END,
                TF_ANCHOR_START, TF_ES_READWRITE, TF_IAS_QUERYONLY, TF_INVALID_COOKIE,
                TF_SD_READONLY, TF_SELECTION, TF_SELECTIONSTYLE, TF_TMF_SECUREMODE,
                TF_TMF_UIELEMENTENABLEDONLY,
            },
            WindowsAndMessaging::{ES_PASSWORD, GWL_STYLE, GetClassNameW, GetWindowLongW},
        },
    },
    core::{BOOL, Interface, Ref, implement},
};
use windows_core::IUnknownImpl;

use crate::{
    bridge::{Connection, Reply},
    decision::{KeyDecision, KeyModifiers, PreviewKey, preview_eaten},
    panel::Panel,
    protocol::{CompositionUpdate, KeyKind, KeyRequest, PIPE_NAME},
    scope::Scope,
};

#[derive(Default, Debug, PartialEq, Eq)]
enum Language {
    #[default]
    Chinese,
    Finishing(String),
    English,
}

#[derive(Default)]
struct Shared {
    client_id: Cell<u32>,
    thread: RefCell<Option<ITfThreadMgr>>,
    cookie: Cell<u32>,
    context: RefCell<Option<ITfContext>>,
    composition: RefCell<Option<ITfComposition>>,
    panel: RefCell<Option<Rc<Panel>>>,
    idle: RefCell<Option<Connection>>,
    waiting: RefCell<Option<Receiver<Reply>>>,
    queue: RefCell<VecDeque<KeyRequest>>,
    pending: Cell<Option<KeyRequest>>,
    last_try: Cell<Option<Instant>>,
    erased_at: Cell<Option<Instant>>,
    epoch: Cell<u64>,
    active: Cell<bool>,
    editing: Cell<bool>,
    visible: RefCell<String>,
    language: RefCell<Language>,
    shift: Cell<bool>,
}

#[implement(
    ITfTextInputProcessor,
    ITfTextInputProcessorEx,
    ITfKeyEventSink,
    ITfThreadMgrEventSink,
    ITfCompositionSink
)]
pub(crate) struct TextService {
    shared: Rc<Shared>,
    _lease: crate::ModuleLease,
}

impl TextService {
    pub(crate) fn production() -> Self {
        Self {
            _lease: crate::ModuleLease::new(),
            shared: Rc::default(),
        }
    }
}

impl Shared {
    fn create_panel(self: &Rc<Self>, sink: ITfCompositionSink) -> windows_core::Result<Panel> {
        let weak = Rc::downgrade(self);
        let sink = sink.downgrade()?;
        Panel::new(move |key| {
            if let (Some(shared), Some(sink)) = (weak.upgrade(), sink.upgrade()) {
                shared.notify(&sink, key);
            }
        })
    }

    fn panel(&self) -> Option<Rc<Panel>> {
        self.panel.borrow().clone()
    }

    fn connect(&self) {
        if self.waiting.borrow().is_some()
            || self.idle.borrow().is_some()
            || self
                .last_try
                .get()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return;
        }
        if let Some(panel) = self.panel() {
            self.last_try.set(Some(Instant::now()));
            self.waiting
                .replace(Connection::new(PIPE_NAME).submit(panel.hwnd, None));
        }
    }

    fn reset(&self) {
        if self.finishing() {
            self.language.replace(Language::Chinese);
        }
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.active.set(false);
        self.editing.set(false);
        self.visible.borrow_mut().clear();
        self.pending.set(None);
        self.waiting.take();
        self.idle.take();
        self.queue.borrow_mut().clear();
        self.context.take();
        self.last_try.set(None);
        self.erased_at.set(None);
        if let Some(panel) = self.panel() {
            panel.hide();
        }
    }

    fn pump(&self) -> bool {
        if self.pending.get().is_some() || self.editing.get() {
            return true;
        }
        let Some(key) = self.queue.borrow_mut().pop_front() else {
            return true;
        };
        let (Some(connection), Some(panel)) = (self.idle.take(), self.panel()) else {
            return false;
        };
        self.waiting
            .replace(connection.submit(panel.hwnd, Some(key)));
        self.pending.set(Some(key));
        self.waiting.borrow().is_some()
    }

    fn enqueue(&self, key: KeyRequest) -> bool {
        if self.queue.borrow().len() >= 128 {
            return false;
        }
        if matches!(key.kind, KeyKind::Char(_)) {
            self.active.set(true);
        } else if matches!(key.kind, KeyKind::Escape | KeyKind::Enter) {
            self.active.set(false);
        }
        self.queue.borrow_mut().push_back(key);
        self.pump()
    }

    fn accepts(&self, scope: Scope) -> bool {
        match scope {
            Scope::Allowed => true,
            Scope::Unavailable => false,
            Scope::Blocked => {
                self.shift.set(false);
                self.cancel();
                false
            }
        }
    }

    fn finishing(&self) -> bool {
        matches!(*self.language.borrow(), Language::Finishing(_))
    }

    fn toggle_language(&self) -> bool {
        if self.finishing() {
            return false;
        }
        if self.active.get()
            && !self.enqueue(map_virtual_key(VK_RETURN.0.into(), false, false, false))
        {
            return false;
        }
        let mut language = self.language.borrow_mut();
        *language = if self.pending.get().is_some() || self.editing.get() {
            Language::Finishing(String::new())
        } else if *language == Language::English {
            Language::Chinese
        } else {
            Language::English
        };
        true
    }

    fn defer_literal(&self, text: &str) -> bool {
        let mut language = self.language.borrow_mut();
        let Language::Finishing(tail) = &mut *language else {
            return false;
        };
        if tail.len() + text.len() > 512 {
            return false;
        }
        tail.push_str(text);
        true
    }

    // Invoked only after the host has closed the old composition range. The
    // buffered English text goes into a separate insertion, never through IPC.
    fn after_commit(&self) -> Option<String> {
        if !self.queue.borrow().is_empty() || !self.finishing() {
            return None;
        }
        let Language::Finishing(tail) = self.language.replace(Language::English) else {
            return None;
        };
        Some(tail)
    }

    fn notify(self: &Rc<Self>, sink: &ITfCompositionSink, click: Option<KeyKind>) {
        if let Some(kind) = click {
            if self.active.get() && self.pending.get().is_none() && !self.editing.get() {
                self.enqueue(KeyRequest {
                    kind,
                    shift: false,
                    ctrl: false,
                    alt: false,
                });
            }
            return;
        }
        let reply = self
            .waiting
            .borrow()
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        let Some(Reply {
            connection,
            decision,
            update,
        }) = reply
        else {
            return;
        };
        self.waiting.take();
        let key = self.pending.take();
        if connection.session_open() {
            self.idle.replace(Some(connection));
        }
        let Some(mut decision) = decision else { return };
        if key.is_some_and(|key| key.kind == KeyKind::Backspace)
            && update.consumed
            && update.preedit.is_empty()
        {
            self.erased_at.set(Some(Instant::now()));
        }
        if decision == KeyDecision::ReturnToHost {
            // This key has already been accepted by TSF. Preserve printable
            // input if the peer died while it was in flight, never replay it.
            let literal = match key.map(|k| k.kind) {
                Some(KeyKind::Char(ch)) => Some(ch.to_string()),
                Some(KeyKind::Space) => Some(" ".to_owned()),
                Some(KeyKind::Digit(n)) => Some(n.to_string()),
                _ => None,
            };
            if self.idle.borrow().is_some()
                && literal.is_none()
                && !(self.finishing() && self.queue.borrow().is_empty())
            {
                // A repeated editing key can be queued before the preceding
                // backspace reply tells the apartment that the code is empty.
                if self.queue.borrow().is_empty() && update.preedit.is_empty() {
                    self.active.set(false);
                    self.context.take();
                }
                if !self.pump() {
                    self.cancel();
                }
                return;
            }
            let mut fallback = self.visible.take();
            fallback.push_str(&literal.unwrap_or_default());
            if self.idle.borrow().is_none() {
                for queued in self.queue.borrow_mut().drain(..) {
                    match queued.kind {
                        KeyKind::Char(ch) => fallback.push(ch),
                        KeyKind::Space => fallback.push(' '),
                        KeyKind::Digit(n) => fallback.push(char::from(b'0' + n)),
                        _ => {}
                    }
                }
            }
            decision = KeyDecision::CommitAndEnd(fallback);
        }
        let context = self.context.borrow().clone();
        let Some(context) = context else { return };
        let thread = self.thread.borrow().clone();
        let focused =
            thread.and_then(|tm| unsafe { tm.GetFocus().and_then(|doc| doc.GetTop()).ok() });
        if focused.as_ref() != Some(&context) {
            self.cancel();
            return;
        }
        self.editing.set(true);
        let edit: ITfEditSession = ApplyEdit {
            context: context.clone(),
            shared: self.clone(),
            sink: sink.clone(),
            epoch: self.epoch.get(),
            decision,
            update,
        }
        .into();
        let result =
            unsafe { context.RequestEditSession(self.client_id.get(), &edit, TF_ES_READWRITE) };
        if result.and_then(|hr| hr.ok()).is_err() {
            self.cancel();
        }
    }

    fn cancel(&self) {
        self.end_composition(true);
    }

    fn end_composition(&self, discard: bool) {
        let context = self.context.take();
        let composition = self.composition.take();
        self.reset();
        if let (Some(context), Some(composition)) = (context, composition) {
            let edit: ITfEditSession = EndEdit {
                composition,
                discard,
                _lease: crate::ModuleLease::new(),
            }
            .into();
            unsafe {
                let _ = context.RequestEditSession(self.client_id.get(), &edit, TF_ES_READWRITE);
            }
        }
    }
}

#[implement(ITfEditSession)]
struct EndEdit {
    composition: ITfComposition,
    discard: bool,
    _lease: crate::ModuleLease,
}

impl ITfEditSession_Impl for EndEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> windows_core::Result<()> {
        crate::com(|| unsafe {
            if self.discard {
                self.composition.GetRange()?.SetText(ec, 0, &[])?;
            }
            self.composition.EndComposition(ec)
        })
    }
}

impl TextService_Impl {
    fn lose_focus(&self) {
        self.shared.shift.set(false);
        self.shared.erased_at.set(None);
        if self.shared.context.borrow().is_some() {
            self.shared.cancel();
        }
    }

    fn guard_backspace(&self, key: &KeyRequest, lparam: LPARAM) -> bool {
        key.kind == KeyKind::Backspace
            && lparam.0 & (1 << 30) != 0
            && !self.shared.active.get()
            && self
                .shared
                .erased_at
                .get()
                .is_some_and(|at| at.elapsed() < Duration::from_millis(500))
    }

    fn wants(
        &self,
        context: Option<&ITfContext>,
        key: &KeyRequest,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> bool {
        if key.ctrl || key.alt || key_down(VK_LWIN.0) || key_down(VK_RWIN.0) {
            return false;
        }
        if self.shared.finishing() {
            return self.ready_for_input(context)
                && self.shared.finishing()
                && printable(wparam, lparam).is_some();
        }
        if key.shift
            || *self.shared.language.borrow() == Language::English
            || unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0
            || !self.ready_for_input(context)
        {
            return false;
        }
        self.guard_backspace(key, lparam)
            || preview_eaten(
                true,
                !self.shared.active.get(),
                preview_kind(key),
                KeyModifiers {
                    ctrl: key.ctrl,
                    alt: key.alt,
                },
            )
    }

    fn can_toggle_language(&self, context: Option<&ITfContext>) -> bool {
        self.shared.shift.get()
            && !self.shared.finishing()
            && !key_down(VK_CONTROL.0)
            && !key_down(VK_MENU.0)
            && !key_down(VK_LWIN.0)
            && !key_down(VK_RWIN.0)
            && self.ready_for_input(context)
    }

    fn ready_for_input(&self, context: Option<&ITfContext>) -> bool {
        let Some(context) = context else { return false };
        if self
            .shared
            .context
            .borrow()
            .as_ref()
            .is_some_and(|c| c != context)
        {
            self.lose_focus();
        }
        if !editable(context) {
            self.lose_focus();
            return false;
        }
        if !self.shared.editing.get()
            && self
                .shared
                .idle
                .borrow()
                .as_ref()
                .is_some_and(|c| !c.peer_connected())
        {
            // Release the existing range in place. This key still belongs to
            // the host, even if the asynchronous reconnect succeeds immediately.
            self.shared.end_composition(false);
            self.shared.connect();
            return false;
        }
        self.shared.connect();
        self.shared.idle.borrow().is_some() || self.shared.pending.get().is_some()
    }
}

fn editable(context: &ITfContext) -> bool {
    unsafe {
        if !context
            .GetStatus()
            .is_ok_and(|s| s.dwDynamicFlags & TF_SD_READONLY == 0)
        {
            return false;
        }
        if let Ok(hwnd) = context.GetActiveView().and_then(|view| view.GetWnd()) {
            let mut class = [0u16; 64];
            let len = GetClassNameW(hwnd, &mut class);
            if len > 0
                && String::from_utf16_lossy(&class[..len as usize])
                    .to_ascii_lowercase()
                    .contains("edit")
                && GetWindowLongW(hwnd, GWL_STYLE) & ES_PASSWORD != 0
            {
                return false;
            }
        }
        true
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> windows_core::Result<()> {
        crate::com(|| Ok(()))
    }
    fn OnUninitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> windows_core::Result<()> {
        crate::com(|| Ok(()))
    }
    fn OnSetFocus(
        &self,
        new: Ref<ITfDocumentMgr>,
        old: Ref<ITfDocumentMgr>,
    ) -> windows_core::Result<()> {
        crate::com(|| {
            if new.as_ref() != old.as_ref() {
                self.lose_focus();
                if !new.is_null() {
                    self.shared.connect();
                }
            }
            Ok(())
        })
    }
    fn OnPushContext(&self, _: Ref<ITfContext>) -> windows_core::Result<()> {
        crate::com(|| {
            self.lose_focus();
            self.shared.connect();
            Ok(())
        })
    }
    fn OnPopContext(&self, context: Ref<ITfContext>) -> windows_core::Result<()> {
        crate::com(|| {
            if self.shared.context.borrow().as_ref() == context.as_ref() {
                self.lose_focus();
                self.shared.connect();
            };
            Ok(())
        })
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Ref<ITfThreadMgr>, tid: u32) -> windows_core::Result<()> {
        crate::com(|| {
            let thread = ptim.as_ref().ok_or(E_INVALIDARG)?;
            if self.shared.thread.borrow().is_some() {
                return Err(E_FAIL.into());
            }
            let mgr = thread.cast::<ITfKeystrokeMgr>()?;
            let source = thread.cast::<ITfSource>()?;
            let panel = self.shared.create_panel(self.to_interface())?;
            let events = self.to_interface::<ITfThreadMgrEventSink>();
            let cookie = unsafe { source.AdviseSink(&ITfThreadMgrEventSink::IID, &events)? };
            if let Err(err) = unsafe {
                mgr.AdviseKeyEventSink(tid, &self.to_interface::<ITfKeyEventSink>(), true)
            } {
                unsafe {
                    let _ = source.UnadviseSink(cookie);
                }
                return Err(err);
            }
            self.shared.client_id.set(tid);
            self.shared.cookie.set(cookie);
            self.shared.thread.replace(Some(thread.clone()));
            self.shared.panel.replace(Some(Rc::new(panel)));
            #[cfg(test)]
            crate::desktop_test::SINK
                .with(|slot| slot.replace(Some(self.to_interface::<ITfKeyEventSink>())));
            self.shared.connect();
            Ok(())
        })
    }

    fn Deactivate(&self) -> windows_core::Result<()> {
        crate::com(|| {
            #[cfg(test)]
            crate::desktop_test::SINK.with(|slot| slot.take());
            if let Some(thread) = self.shared.thread.take() {
                if let Ok(source) = thread.cast::<ITfSource>() {
                    unsafe {
                        let _ = source.UnadviseSink(self.shared.cookie.replace(TF_INVALID_COOKIE));
                    }
                }
                if let Ok(mgr) = thread.cast::<ITfKeystrokeMgr>() {
                    unsafe {
                        let _ = mgr.UnadviseKeyEventSink(self.shared.client_id.get());
                    }
                }
            }
            self.shared.cancel();
            self.shared.panel.take();
            self.shared.language.replace(Language::Chinese);
            self.shared.shift.set(false);
            Ok(())
        })
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(
        &self,
        ptim: Ref<ITfThreadMgr>,
        tid: u32,
        dwflags: u32,
    ) -> windows_core::Result<()> {
        crate::com(|| {
            if dwflags & (TF_TMF_SECUREMODE | TF_TMF_UIELEMENTENABLEDONLY) != 0 {
                return Ok(());
            }
            ITfTextInputProcessor_Impl::Activate(self, ptim, tid)
        })
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> windows_core::Result<()> {
        crate::com(|| {
            if foreground.as_bool() {
                self.shared.connect();
            } else {
                self.lose_focus();
            }
            Ok(())
        })
    }

    fn OnTestKeyDown(
        &self,
        pic: Ref<ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        crate::com(|| {
            let key = current_key(wparam.0 as u32);
            if lparam.0 & (1 << 30) == 0 {
                self.shared.erased_at.set(None);
                self.shared.shift.set(
                    wparam.0 == VK_SHIFT.0 as usize
                        && !key.ctrl
                        && !key.alt
                        && !key_down(VK_LWIN.0)
                        && !key_down(VK_RWIN.0)
                        && self.ready_for_input(pic.as_ref()),
                );
            }
            Ok(self.wants(pic.as_ref(), &key, wparam, lparam).into())
        })
    }

    fn OnTestKeyUp(
        &self,
        pic: Ref<ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        crate::com(|| {
            Ok((wparam.0 == VK_SHIFT.0 as usize && self.can_toggle_language(pic.as_ref())).into())
        })
    }

    fn OnKeyDown(
        &self,
        pic: Ref<ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        crate::com(|| {
            let key = current_key(wparam.0 as u32);
            if !self.wants(pic.as_ref(), &key, wparam, lparam) {
                return Ok(false.into());
            }
            if self.guard_backspace(&key, lparam) {
                return Ok(true.into());
            }
            let Some(context) = pic.as_ref() else {
                return Ok(false.into());
            };
            let epoch = self.shared.epoch.get();
            let scope = crate::scope::check(context, self.shared.client_id.get());
            // RequestEditSession can reenter the apartment and change focus or
            // finish the language switch before this dispatch resumes.
            if epoch != self.shared.epoch.get() || !self.shared.accepts(scope) {
                return Ok(false.into());
            }
            if self.shared.finishing() {
                return Ok(printable(wparam, lparam)
                    .is_some_and(|s| self.shared.defer_literal(&s))
                    .into());
            }
            if *self.shared.language.borrow() == Language::English {
                return Ok(false.into());
            }
            self.shared.context.replace(Some(context.clone()));
            let eaten = self.shared.enqueue(key);
            if !eaten {
                self.lose_focus();
            }
            Ok(eaten.into())
        })
    }

    fn OnKeyUp(
        &self,
        pic: Ref<ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        crate::com(|| {
            if wparam.0 != VK_SHIFT.0 as usize {
                return Ok(false.into());
            }
            let toggle = self.can_toggle_language(pic.as_ref());
            self.shared.shift.set(false);
            if !toggle
                || !pic.as_ref().is_some_and(|context| {
                    self.shared
                        .accepts(crate::scope::check(context, self.shared.client_id.get()))
                })
            {
                return Ok(false.into());
            }
            if !self.shared.toggle_language() {
                self.lose_focus();
                return Ok(false.into());
            }
            Ok(true.into())
        })
    }

    fn OnPreservedKey(
        &self,
        _pic: Ref<ITfContext>,
        _rguid: *const windows_core::GUID,
    ) -> windows_core::Result<BOOL> {
        crate::com(|| Ok(false.into()))
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        composition: Ref<ITfComposition>,
    ) -> windows_core::Result<()> {
        crate::com(|| {
            if composition.as_ref().is_some()
                && self.shared.composition.borrow().as_ref() == composition.as_ref()
            {
                self.shared.composition.take();
                self.shared.reset();
                self.shared.connect();
            }
            Ok(())
        })
    }
}

#[implement(ITfEditSession)]
struct ApplyEdit {
    context: ITfContext,
    shared: Rc<Shared>,
    sink: ITfCompositionSink,
    decision: KeyDecision,
    update: CompositionUpdate,
    epoch: u64,
}

impl ITfEditSession_Impl for ApplyEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> windows_core::Result<()> {
        crate::com(|| {
            if self.epoch != self.shared.epoch.get() {
                return Ok(());
            }
            let mut result = match &self.decision {
                KeyDecision::ReturnToHost => Ok(()),
                KeyDecision::UpdatePreedit(text) if text.is_empty() => {
                    finish(ec, &self.context, &self.shared, "")
                }
                KeyDecision::UpdatePreedit(_) => {
                    set_preedit(ec, &self.context, &self.shared, &self.sink, &self.update)
                }
                KeyDecision::CommitAndEnd(text) => finish(ec, &self.context, &self.shared, text),
            };
            if result.is_ok()
                && self.epoch == self.shared.epoch.get()
                && self.update.preedit.is_empty()
                && let Some(tail) = self.shared.after_commit()
                && !tail.is_empty()
            {
                result = finish(ec, &self.context, &self.shared, &tail);
            }
            if self.epoch == self.shared.epoch.get() {
                self.shared.editing.set(false);
                self.shared.visible.replace(self.update.preedit.clone());
                if self.shared.queue.borrow().is_empty() {
                    self.shared.active.set(!self.update.preedit.is_empty());
                    if !self.shared.active.get() {
                        self.shared.context.take();
                    }
                }
                if result.is_err() || self.shared.idle.borrow().is_none() || !self.shared.pump() {
                    self.shared.cancel();
                }
            }
            result
        })
    }
}

fn set_preedit(
    ec: u32,
    context: &ITfContext,
    shared: &Shared,
    sink: &ITfCompositionSink,
    update: &CompositionUpdate,
) -> windows_core::Result<()> {
    let current = shared.composition.borrow().clone();
    let composition = if let Some(current) = current {
        current
    } else {
        let insert = context.cast::<ITfInsertAtSelection>()?;
        // Query before mutation: NOQUERY returns a null range and cannot be
        // used to start a composition. A rejected start must not insert text.
        let range = unsafe { insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[]) }?;
        let site = context.cast::<ITfContextComposition>()?;
        let created = unsafe { site.StartComposition(ec, &range, sink) }?;
        shared.composition.replace(Some(created.clone()));
        created
    };
    let range = unsafe { composition.GetRange()? };
    unsafe { range.SetText(ec, 0, &utf16(&update.preedit))? };
    let caret = unsafe { range.Clone()? };
    let mut shifted = 0;
    unsafe {
        caret.ShiftStart(ec, update.cursor as i32, &mut shifted, std::ptr::null())?;
        caret.Collapse(ec, TF_ANCHOR_START)?;
    }
    set_selection(ec, context, &caret)?;
    if let Some(panel) = shared.panel()
        && let Ok(view) = unsafe { context.GetActiveView() }
    {
        let mut rect = RECT::default();
        let mut clipped = BOOL::default();
        if unsafe { view.GetTextExt(ec, &caret, &mut rect, &mut clipped) }.is_err()
            || rect.bottom <= rect.top
        {
            if let Ok(area) = unsafe { view.GetScreenExt() } {
                rect = RECT {
                    bottom: area.top.saturating_add(24),
                    ..area
                };
            } else {
                panel.hide();
                return Ok(());
            }
        }
        panel.show(rect, update);
    }
    Ok(())
}

fn finish(ec: u32, context: &ITfContext, shared: &Shared, text: &str) -> windows_core::Result<()> {
    if let Some(panel) = shared.panel() {
        panel.hide();
    }
    if let Some(composition) = shared.composition.take() {
        let range = unsafe { composition.GetRange() }?;
        unsafe {
            let result = range.SetText(ec, 0, &utf16(text));
            composition.EndComposition(ec)?;
            result?;
            range.Collapse(ec, TF_ANCHOR_END)?;
        }
        return set_selection(ec, context, &range);
    }
    if !text.is_empty() {
        let insert = context.cast::<ITfInsertAtSelection>()?;
        let range = unsafe { insert.InsertTextAtSelection(ec, Default::default(), &utf16(text))? };
        unsafe { range.Collapse(ec, TF_ANCHOR_END)? };
        set_selection(ec, context, &range)?;
    }
    Ok(())
}

fn set_selection(ec: u32, context: &ITfContext, range: &ITfRange) -> windows_core::Result<()> {
    let mut selection = TF_SELECTION {
        range: ManuallyDrop::new(Some(range.clone())),
        style: TF_SELECTIONSTYLE {
            ase: TF_AE_NONE,
            fInterimChar: false.into(),
        },
    };
    let result = unsafe { context.SetSelection(ec, std::slice::from_ref(&selection)) };
    unsafe {
        ManuallyDrop::drop(&mut selection.range);
    }
    result
}

pub(crate) fn map_virtual_key(vk: u32, shift: bool, ctrl: bool, alt: bool) -> KeyRequest {
    let modifiers = (shift, ctrl, alt);
    let kind = match vk {
        value if value == u32::from(VK_BACK.0) => KeyKind::Backspace,
        value if value == u32::from(VK_ESCAPE.0) => KeyKind::Escape,
        value if value == u32::from(VK_SPACE.0) => KeyKind::Space,
        value if value == u32::from(VK_RETURN.0) => KeyKind::Enter,
        value if value == u32::from(VK_LEFT.0) => KeyKind::Left,
        value if value == u32::from(VK_RIGHT.0) => KeyKind::Right,
        value if value == u32::from(VK_UP.0) => KeyKind::Up,
        value if value == u32::from(VK_DOWN.0) => KeyKind::Down,
        value if value == u32::from(VK_OEM_1.0) => KeyKind::Down,
        value if value == u32::from(VK_OEM_4.0) => KeyKind::Char('['),
        value if value == u32::from(VK_OEM_6.0) => KeyKind::Char(']'),
        value if value == u32::from(VK_OEM_7.0) => KeyKind::Char('\''),
        value if value == u32::from(VK_DELETE.0) => KeyKind::Delete,
        value if value == u32::from(VK_PRIOR.0) || value == u32::from(VK_OEM_MINUS.0) => {
            KeyKind::PageUp
        }
        value if value == u32::from(VK_NEXT.0) || value == u32::from(VK_OEM_PLUS.0) => {
            KeyKind::PageDown
        }
        value if (0x30..=0x39).contains(&value) => KeyKind::Digit((value - 0x30) as u8),
        value if (0x41..=0x5A).contains(&value) => {
            let ascii = value as u8;
            let ch = if shift {
                char::from(ascii)
            } else {
                char::from(ascii).to_ascii_lowercase()
            };
            KeyKind::Char(ch)
        }
        _ => KeyKind::Other,
    };
    KeyRequest {
        kind,
        shift: modifiers.0,
        ctrl: modifiers.1,
        alt: modifiers.2,
    }
}

fn current_key(vk: u32) -> KeyRequest {
    map_virtual_key(
        vk,
        key_down(VK_SHIFT.0),
        key_down(VK_CONTROL.0),
        key_down(VK_MENU.0),
    )
}

fn printable(wparam: WPARAM, lparam: LPARAM) -> Option<String> {
    let mut state = [0; 256];
    let mut text = [0; 8];
    // Bit 2 prevents preview from changing the keyboard's dead-key state.
    let count = unsafe {
        GetKeyboardState(&mut state).ok()?;
        ToUnicode(
            wparam.0 as u32,
            (lparam.0 as u32 >> 16) & 0xff,
            Some(&state),
            &mut text,
            4,
        )
    };
    let value = String::from_utf16(text.get(..usize::try_from(count).ok()?)?).ok()?;
    (!value.is_empty() && !value.chars().any(char::is_control)).then_some(value)
}

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads the calling thread's keyboard state.
    let state = unsafe { GetKeyState(i32::from(vk)) };
    state < 0
}

fn preview_kind(key: &KeyRequest) -> PreviewKey {
    match key.kind {
        KeyKind::Char('\'' | '[' | ']')
        | KeyKind::Up
        | KeyKind::Down
        | KeyKind::Left
        | KeyKind::Right
        | KeyKind::Digit(0..=9)
        | KeyKind::PageUp
        | KeyKind::PageDown
        | KeyKind::Delete => PreviewKey::Editing,
        KeyKind::Char(_) => PreviewKey::Char,
        KeyKind::Backspace => PreviewKey::Backspace,
        KeyKind::Escape => PreviewKey::Escape,
        KeyKind::Space => PreviewKey::Space,
        KeyKind::Enter => PreviewKey::Enter,
        _ => PreviewKey::Other,
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::KeyDecision;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::Win32::{
        Foundation::{ERROR_PIPE_CONNECTED, HANDLE},
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        },
    };
    use windows::core::PCWSTR;

    #[test]
    fn unavailable_scope_preserves_composition_but_blocked_discards_it() {
        let shared = Shared::default();
        shared.visible.replace("ni".into());
        shared.active.set(true);
        assert!(!shared.accepts(Scope::Unavailable));
        assert!(shared.active.get());
        assert_eq!(*shared.visible.borrow(), "ni");
        assert!(shared.accepts(Scope::Allowed));
        assert!(!shared.accepts(Scope::Blocked));
        assert!(!shared.active.get());
        assert!(shared.visible.borrow().is_empty());
    }

    #[test]
    fn shift_defers_literals_until_the_enter_edit_not_the_preceding_reply() {
        let shared = Shared::default();
        shared.active.set(true);
        shared
            .pending
            .set(Some(map_virtual_key(0x41, false, false, false)));
        assert!(shared.toggle_language());
        assert!(shared.finishing());
        assert!(shared.defer_literal("X"));
        assert_eq!(shared.after_commit(), None);
        assert_eq!(
            shared.queue.borrow_mut().pop_front().unwrap().kind,
            KeyKind::Enter
        );
        shared.pending.set(None);
        shared.editing.set(true);
        assert!(shared.defer_literal("yz"));
        assert_eq!(shared.after_commit().as_deref(), Some("Xyz"));
        assert_eq!(shared.after_commit(), None);
        assert_eq!(*shared.language.borrow(), Language::English);
        assert!(!shared.defer_literal("!"));
    }

    #[test]
    fn shift_while_an_edit_is_in_flight_is_cancelled_on_focus_loss() {
        let shared = Shared::default();
        shared.editing.set(true);
        assert!(shared.toggle_language());
        assert!(shared.defer_literal("old"));
        shared.cancel();
        assert_eq!(shared.after_commit(), None);
        assert_eq!(*shared.language.borrow(), Language::Chinese);
        assert!(shared.toggle_language());
        assert_eq!(*shared.language.borrow(), Language::English);
        assert!(shared.toggle_language());
        assert_eq!(*shared.language.borrow(), Language::Chinese);
    }

    #[test]
    fn rejected_printable_resets_remote_preedit_before_the_next_key() {
        let name = unique_pipe_name("Reset");
        let ready = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let replies = [
            br#"{"op":"update","v":1,"id":1,"preedit":"a","candidates":[],"commit":null,"consumed":false}"#.as_slice(),
            br#"{"op":"update","v":1,"id":2,"preedit":"","candidates":[],"commit":null,"consumed":false}"#,
            br#"{"op":"update","v":1,"id":3,"preedit":"i","candidates":[],"commit":null,"consumed":true}"#,
        ].map(|json| crate::protocol::encode_frame(json).unwrap());
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_script(&name, &ready, &seen, &replies));
            wait_ready(&server, &ready);
            let mut connection = Connection::new(&name);
            connection.activate_session();
            assert_eq!(
                connection.handle_key(map_virtual_key(VK_OEM_7.0.into(), false, false, false)),
                KeyDecision::ReturnToHost
            );
            assert_eq!(
                connection.handle_key(map_virtual_key(0x49, false, false, false)),
                KeyDecision::UpdatePreedit("i".into())
            );
            connection.end_session();
            server.join().unwrap();
        });
        let requests = String::from_utf8(seen.into_inner().unwrap()).unwrap();
        assert!(
            requests.find("\"op\":\"reset\"").unwrap() < requests.find("\"ch\":\"i\"").unwrap()
        );
    }

    #[test]
    fn reentrant_com_borrow_failure_returns_an_hresult() {
        use windows_core::AsImpl;
        let _lock = crate::tests::COM_TEST.lock().unwrap();
        let tip: ITfTextInputProcessor = TextService::production().into();
        let service: &TextService = unsafe { tip.as_impl() };
        let sink: ITfKeyEventSink = tip.cast().unwrap();
        let busy = service.shared.context.borrow_mut();
        let error = unsafe { sink.OnSetFocus(false) }.unwrap_err();
        assert_eq!(error.code(), windows::Win32::Foundation::E_UNEXPECTED);
        drop(busy);
        unsafe { sink.OnSetFocus(false) }.unwrap();
    }

    #[test]
    fn releasing_tip_without_deactivate_releases_the_panel_and_module() {
        use windows::Win32::Foundation::{S_FALSE, S_OK};
        use windows_core::AsImpl;

        let _lock = crate::tests::COM_TEST.lock().unwrap();
        let tip: ITfTextInputProcessor = TextService::production().into();
        let service: &TextService = unsafe { tip.as_impl() };
        let probe = Rc::downgrade(&service.shared);
        let panel = service.shared.create_panel(tip.cast().unwrap()).unwrap();
        service.shared.panel.replace(Some(Rc::new(panel)));
        assert_eq!(crate::DllCanUnloadNow(), S_FALSE);
        drop(tip);
        assert!(probe.upgrade().is_none());
        assert_eq!(crate::OBJECTS.load(Ordering::SeqCst), 0);
        assert_eq!(crate::DllCanUnloadNow(), S_OK);
    }

    #[test]
    fn activation_holds_one_pipe_until_deactivate() {
        let name = unique_pipe_name("Hold");
        assert_ne!(name, PIPE_NAME);
        let connects = Arc::new(AtomicU32::new(0));
        let ready = AtomicBool::new(false);
        let connected = Arc::clone(&connects);
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_hold(&name, &ready, &connected));
            wait_ready(&server, &ready);
            let mut service = Connection::new(&name);
            service.activate_session();
            assert!(service.session_open());
            let start = Instant::now();
            while connects.load(Ordering::SeqCst) == 0 {
                if start.elapsed() > Duration::from_secs(5) {
                    panic!("service did not connect");
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(connects.load(Ordering::SeqCst), 1);
            assert!(service.session_open());
            service.end_session();
            assert!(!service.session_open());
            server.join().unwrap();
        });
    }

    #[test]
    fn missing_service_does_not_consume_or_panic() {
        let mut service = Connection::new(unique_pipe_name("Down"));
        service.activate_session();
        assert!(!service.session_open());
        let decision = service.handle_key(KeyRequest {
            kind: KeyKind::Char('a'),
            shift: false,
            ctrl: false,
            alt: false,
        });
        assert_eq!(decision, KeyDecision::ReturnToHost);
    }

    #[test]
    fn key_is_sent_and_interpreted_without_a_popup() {
        let name = unique_pipe_name("Key");
        let ready = AtomicBool::new(false);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_reply(&name, &ready, &recorded));
            wait_ready(&server, &ready);
            let mut service = Connection::new(&name);
            service.activate_session();
            let decision = service.handle_key(KeyRequest {
                kind: KeyKind::Char('a'),
                shift: false,
                ctrl: false,
                alt: false,
            });
            assert_eq!(decision, KeyDecision::UpdatePreedit("a".into()));
            let ctrl = service.handle_key(KeyRequest {
                kind: KeyKind::Char('c'),
                shift: false,
                ctrl: true,
                alt: false,
            });
            assert_eq!(ctrl, KeyDecision::ReturnToHost);
            service.end_session();
            server.join().unwrap();
        });
        let bytes = seen.lock().unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains("\"op\":\"key\""));
        assert!(text.contains("\"ch\":\"a\""));
    }

    #[test]
    fn absent_service_returns_the_key_and_present_service_interprets_commit_and_preedit() {
        let absent = unique_pipe_name("Absent");
        assert_ne!(absent, PIPE_NAME);
        let mut down = Connection::new(&absent);
        down.activate_session();
        assert!(!down.session_open());
        assert_eq!(
            down.handle_key(KeyRequest {
                kind: KeyKind::Char('a'),
                shift: false,
                ctrl: false,
                alt: false,
            }),
            KeyDecision::ReturnToHost
        );

        let name = unique_pipe_name("Interpret");
        assert_ne!(name, PIPE_NAME);
        let ready = AtomicBool::new(false);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let replies = [
            crate::protocol::encode_frame(
                r#"{"op":"update","v":1,"id":1,"preedit":"你好","candidates":[],"commit":null,"consumed":true}"#
                    .as_bytes(),
            )
            .unwrap(),
            crate::protocol::encode_frame(
                r#"{"op":"update","v":1,"id":2,"preedit":"","candidates":[{"text":"你好"}],"commit":"你好","consumed":true}"#
                    .as_bytes(),
            )
            .unwrap(),
            crate::protocol::encode_frame(
                r#"{"op":"update","v":1,"id":3,"preedit":"","candidates":[],"commit":null,"consumed":false}"#
                    .as_bytes(),
            )
            .unwrap(),
        ];
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_script(&name, &ready, &recorded, &replies));
            wait_ready(&server, &ready);
            let mut service = Connection::new(&name);
            service.activate_session();
            assert!(service.session_open());
            assert_eq!(
                service.handle_key(KeyRequest {
                    kind: KeyKind::Char('你'),
                    shift: false,
                    ctrl: false,
                    alt: false,
                }),
                KeyDecision::UpdatePreedit("你好".into())
            );
            assert_eq!(
                service.handle_key(KeyRequest {
                    kind: KeyKind::Space,
                    shift: false,
                    ctrl: false,
                    alt: false,
                }),
                KeyDecision::CommitAndEnd("你好".into())
            );
            service.end_session();
            assert!(!service.session_open());
            server.join().unwrap();
        });
        let text = String::from_utf8(seen.lock().unwrap().clone()).unwrap();
        assert!(text.contains("\"ch\":\"你\""));
        assert!(text.contains("\"kind\":\"space\""));
    }

    #[test]
    fn virtual_keys_map_without_touching_the_keyboard() {
        let plain = map_virtual_key(u32::from(b'A'), false, false, false);
        assert_eq!(plain.kind, KeyKind::Char('a'));
        let shifted = map_virtual_key(u32::from(b'A'), true, false, false);
        assert_eq!(shifted.kind, KeyKind::Char('A'));
        let space = map_virtual_key(u32::from(VK_SPACE.0), false, true, false);
        assert_eq!(space.kind, KeyKind::Space);
        assert!(space.ctrl);
        assert!(!preview_eaten(
            true,
            false,
            preview_kind(&space),
            KeyModifiers {
                ctrl: space.ctrl,
                alt: space.alt,
            }
        ));
    }

    fn unique_pipe_name(label: &str) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\Graver.Tip.{label}.{}.{n}", std::process::id())
    }

    fn wait_ready(server: &thread::ScopedJoinHandle<()>, ready: &AtomicBool) {
        let start = Instant::now();
        while !ready.load(Ordering::SeqCst) {
            if server.is_finished() {
                panic!("stub exited before listening");
            }
            if start.elapsed() > Duration::from_secs(5) {
                panic!("stub did not listen");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stub_hold(name: &str, ready: &AtomicBool, connects: &AtomicU32) {
        let pipe = create_stub(name);
        ready.store(true, Ordering::SeqCst);
        connect_stub(&pipe);
        connects.fetch_add(1, Ordering::SeqCst);
        let mut buf = [0u8; 64];
        let _ = blocking_read(&pipe, &mut buf);
    }

    fn stub_reply(name: &str, ready: &AtomicBool, seen: &Mutex<Vec<u8>>) {
        let pipe = create_stub(name);
        ready.store(true, Ordering::SeqCst);
        connect_stub(&pipe);
        let mut buf = [0u8; 512];
        let n = blocking_read(&pipe, &mut buf).unwrap_or(0);
        seen.lock().unwrap().extend_from_slice(&buf[..n]);
        let reply = crate::protocol::encode_frame(
            br#"{"op":"update","v":1,"id":1,"preedit":"a","candidates":[],"commit":null,"consumed":true}"#,
        )
        .unwrap();
        blocking_write(&pipe, &reply);
        let _ = blocking_read(&pipe, &mut buf);
    }

    fn stub_script(name: &str, ready: &AtomicBool, seen: &Mutex<Vec<u8>>, replies: &[Vec<u8>]) {
        let pipe = create_stub(name);
        ready.store(true, Ordering::SeqCst);
        connect_stub(&pipe);
        let mut buf = [0u8; 1024];
        for reply in replies {
            let n = match blocking_read(&pipe, &mut buf) {
                Ok(n) if n > 0 => n,
                _ => return,
            };
            seen.lock().unwrap().extend_from_slice(&buf[..n]);
            blocking_write(&pipe, reply);
        }
        let _ = blocking_read(&pipe, &mut buf);
    }

    fn create_stub(name: &str) -> std::os::windows::io::OwnedHandle {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                None,
            )
        };
        assert!(!handle.is_invalid());
        unsafe { OwnedHandle::from_raw_handle(handle.0) }
    }

    fn connect_stub(pipe: &std::os::windows::io::OwnedHandle) {
        use std::os::windows::io::AsRawHandle;
        match unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) } {
            Ok(()) => {}
            Err(err)
                if err.code() == windows::core::HRESULT::from_win32(ERROR_PIPE_CONNECTED.0) => {}
            Err(err) => panic!("stub connect failed: {err}"),
        }
    }

    fn blocking_read(
        pipe: &std::os::windows::io::OwnedHandle,
        buf: &mut [u8],
    ) -> windows_core::Result<usize> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Storage::FileSystem::ReadFile;
        let mut read = 0u32;
        unsafe {
            ReadFile(
                HANDLE(pipe.as_raw_handle()),
                Some(buf),
                Some(&mut read),
                None,
            )?;
        }
        Ok(read as usize)
    }

    fn blocking_write(pipe: &std::os::windows::io::OwnedHandle, data: &[u8]) {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Storage::FileSystem::WriteFile;
        let mut written = 0u32;
        unsafe {
            WriteFile(
                HANDLE(pipe.as_raw_handle()),
                Some(data),
                Some(&mut written),
                None,
            )
            .expect("stub write");
        }
    }
}
