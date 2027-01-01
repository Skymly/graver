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
                GetKeyState, GetKeyboardState, ToUnicode, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_CAPITAL,
                VK_CONTROL, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_ESCAPE, VK_LEFT,
                VK_LSHIFT, VK_LWIN, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMPAD0, VK_NUMPAD9,
                VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_102,
                VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_NEC_EQUAL, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PRIOR,
                VK_RETURN, VK_RIGHT, VK_RSHIFT, VK_RWIN, VK_SEPARATOR, VK_SHIFT, VK_SPACE,
                VK_SUBTRACT, VK_TAB, VK_UP,
            },
            TextServices::{
                ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
                ITfContextComposition, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
                ITfInsertAtSelection, ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr,
                ITfRange, ITfSource, ITfTextInputProcessor, ITfTextInputProcessor_Impl,
                ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfThreadMgr,
                ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl, TF_AE_NONE, TF_ANCHOR_END,
                TF_ANCHOR_START, TF_ES_READWRITE, TF_IAS_QUERYONLY, TF_INVALID_COOKIE,
                TF_SD_READONLY, TF_SELECTION, TF_SELECTIONSTYLE, TF_TF_MOVESTART,
                TF_TMF_SECUREMODE, TF_TMF_UIELEMENTENABLEDONLY,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InputSettings {
    chinese_punctuation: bool,
    full_width: bool,
    auto_pair_punctuation: bool,
    page_pgup_pgdn: bool,
    page_minus_equal: bool,
    page_comma_period: bool,
    page_brackets: bool,
    page_tab: bool,
    bracket_select: bool,
    second_third_semicolon_quote: bool,
}

impl From<&CompositionUpdate> for InputSettings {
    fn from(update: &CompositionUpdate) -> Self {
        Self {
            chinese_punctuation: update.chinese_punctuation,
            full_width: update.full_width,
            auto_pair_punctuation: update.auto_pair_punctuation,
            page_pgup_pgdn: update.page_pgup_pgdn,
            page_minus_equal: update.page_minus_equal,
            page_comma_period: update.page_comma_period,
            page_brackets: update.page_brackets,
            page_tab: update.page_tab,
            bracket_select: update.bracket_select,
            second_third_semicolon_quote: update.second_third_semicolon_quote,
        }
    }
}

impl Default for InputSettings {
    fn default() -> Self {
        Self::from(&CompositionUpdate::default())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Prediction {
    Pass,
    Eat,
    CheckDigit,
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
    learned_at: Cell<Option<Instant>>,
    epoch: Cell<u64>,
    active: Cell<bool>,
    editing: Cell<bool>,
    visible: RefCell<String>,
    anchor: Cell<Option<RECT>>,
    language: RefCell<Language>,
    settings: Cell<InputSettings>,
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
        self.shift.set(false);
        self.settings.set(InputSettings::default());
        self.visible.borrow_mut().clear();
        self.anchor.set(None);
        self.pending.set(None);
        self.waiting.take();
        self.idle.take();
        self.queue.borrow_mut().clear();
        self.context.take();
        self.last_try.set(None);
        self.erased_at.set(None);
        self.learned_at.set(None);
        if let Some(panel) = self.panel() {
            panel.hide();
        }
    }

    fn take_learning_signal(&self, key: &KeyRequest, repeat: bool) -> bool {
        let Some(at) = self.learned_at.take() else {
            return false;
        };
        !repeat
            && !self.active.get()
            && !self.editing.get()
            && self.pending.get().is_none()
            && !key.ctrl
            && !key.alt
            && !key.shift
            && key.kind == KeyKind::Backspace
            && at.elapsed() <= Duration::from_secs(3)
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
        self.queue.borrow_mut().push_back(key);
        self.reconcile_activity(&self.visible.borrow());
        self.pump()
    }

    fn reconcile_activity(&self, preedit: &str) {
        let settings = self.settings.get();
        let queue = self.queue.borrow();
        let mut active = !preedit.is_empty();
        // A separator can still be part of the composition. Until the next
        // reply, keep subsequent digits and shifted symbols in the same queue.
        let mut address = preedit.contains(['@', ':', '.']);
        let mut head = preedit.to_owned();
        for key in self.pending.get().iter().chain(queue.iter()) {
            if let KeyKind::Char(ch) = key.kind {
                if head.starts_with('v')
                    && ".:-+*/()".contains(ch)
                    && head[1..]
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b".:-+*/()".contains(&b))
                {
                    continue;
                }
                if active && !address {
                    address = match ch {
                        '@' => true,
                        ':' => {
                            matches!(head.to_ascii_lowercase().as_str(), "http" | "https" | "ftp")
                        }
                        '.' => matches!(
                            head.to_ascii_lowercase().as_str(),
                            "www" | "mail" | "news" | "bbs" | "blog"
                        ),
                        _ => false,
                    };
                }
                if address {
                    continue;
                }
                // Paging and selection do not insert their punctuation into
                // the address prefix. Only a syllable separator can do so.
                if ch.is_ascii_alphabetic()
                    || (ch == '\'' && !settings.second_third_semicolon_quote)
                {
                    head.push(ch);
                }
            }
            active = settings.active_after(active, key.kind);
            if !active {
                address = false;
                head.clear();
            }
        }
        self.active.set(active);
        if !active && queue.is_empty() {
            self.context.take();
        }
    }

    fn accepts(&self, scope: Scope) -> bool {
        match scope {
            Scope::Allowed => true,
            Scope::Unavailable | Scope::AfterDigit => false,
            Scope::Blocked => {
                self.cancel();
                false
            }
        }
    }

    fn finishing(&self) -> bool {
        matches!(*self.language.borrow(), Language::Finishing(_))
    }

    fn enter_english(&self) -> Language {
        self.learned_at.set(None);
        // Reset quotes on the worker, after all Chinese keys and before the
        // next one. Reconnecting here would lose an immediate second Shift.
        if let Some(connection) = self.idle.borrow_mut().as_mut() {
            connection.reset_before_next_key();
        }
        self.language.replace(Language::English)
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
        if self
            .pending
            .get()
            .is_some_and(|key| key.kind != KeyKind::UndoLearning)
            || !self.queue.borrow().is_empty()
            || self.editing.get()
        {
            self.language.replace(Language::Finishing(String::new()));
        } else if *self.language.borrow() == Language::English {
            self.language.replace(Language::Chinese);
        } else {
            self.enter_english();
        }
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
        let Language::Finishing(tail) = self.enter_english() else {
            return None;
        };
        Some(tail)
    }

    fn notify(self: &Rc<Self>, sink: &ITfCompositionSink, click: Option<KeyKind>) {
        if let Some(kind) = click {
            if [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                .iter()
                .any(|vk| key_down(vk.0))
            {
                return;
            }
            if self.active.get()
                && self.pending.get().is_none()
                && !self.editing.get()
                && self.queue.borrow().is_empty()
                && !self.finishing()
                && !self.enqueue(KeyRequest {
                    kind,
                    shift: false,
                    ctrl: false,
                    alt: false,
                })
            {
                self.cancel();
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
        // start_pinyin carries the initial snapshot but has no key decision.
        self.settings.set(InputSettings::from(&update));
        if connection.session_open() {
            self.idle.replace(Some(connection));
        }
        let Some(mut decision) = decision else { return };
        if key.is_some_and(|key| key.kind.menu_action()) {
            // Only redraw at the last measured caret. No edit session, literal
            // fallback or key replay may be caused by a context action.
            if self.idle.borrow().is_none() {
                self.cancel();
                return;
            }
            if let (Some(panel), Some(anchor)) = (self.panel(), self.anchor.get()) {
                panel.show(anchor, &update);
            }
            self.reconcile_activity(&update.preedit);
            if !self.pump() {
                self.cancel();
            }
            return;
        }
        if key.is_some_and(|key| key.kind == KeyKind::UndoLearning) {
            // A notification can never request an edit on the host document.
            if self.idle.borrow().is_some() {
                if *self.language.borrow() == Language::English
                    && let Some(connection) = self.idle.borrow_mut().as_mut()
                {
                    connection.reset_before_next_key();
                }
                self.reconcile_activity("");
                if !self.pump() {
                    self.cancel();
                }
                return;
            }
            if self.queue.borrow().is_empty() {
                self.reset();
                return;
            }
            decision = KeyDecision::ReturnToHost;
        }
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
                self.reconcile_activity(&update.preedit);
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
        // A subsequent key can arrive while the host defers this edit. Its
        // prediction starts at this reply, not at the previous visible range.
        self.visible.replace(update.preedit.clone());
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
        // Even an idle session owns quote state. A new focus also needs a
        // fresh settings snapshot before predicting the first key.
        self.shared.cancel();
    }

    fn guard_backspace(&self, key: &KeyRequest, lparam: LPARAM) -> bool {
        key.kind == KeyKind::Backspace
            && !key.shift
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
        if is_shift(wparam.0) {
            return false;
        }
        // Also disarm on repeats and direct OnKeyDown, even for passthrough keys.
        self.shared.shift.set(false);
        let undo = self
            .shared
            .take_learning_signal(key, lparam.0 & (1 << 30) != 0);
        if key.ctrl
            || key.alt
            || key_down(VK_LWIN.0)
            || key_down(VK_RWIN.0)
            || *self.shared.language.borrow() == Language::English
            || unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0
            || !self.ready_for_input(context)
        {
            return false;
        }
        if undo {
            // A pass-through key only reaches OnTestKeyDown. Notify the same
            // session once, without swallowing Backspace or crossing focus.
            if self.allowed(context, false)
                && !self.shared.enqueue(KeyRequest {
                    kind: KeyKind::UndoLearning,
                    ..*key
                })
            {
                self.lose_focus();
            }
            return false;
        }
        let prediction = if self.shared.finishing() {
            if printable(wparam, lparam).is_none() {
                return false;
            }
            Prediction::Eat
        } else if self.guard_backspace(key, lparam) {
            Prediction::Eat
        } else {
            self.shared
                .settings
                .get()
                .predict(self.shared.active.get(), key)
        };
        prediction != Prediction::Pass
            && self.allowed(context, prediction == Prediction::CheckDigit)
    }

    fn allowed(&self, context: Option<&ITfContext>, check_digit: bool) -> bool {
        // Preview and dispatch both check the selection. The synchronous read
        // may reenter the apartment and change focus before it returns.
        let Some(context) = context else { return false };
        let epoch = self.shared.epoch.get();
        let scope = crate::scope::check(context, self.shared.client_id.get(), check_digit);
        epoch == self.shared.epoch.get() && self.shared.accepts(scope)
    }

    fn can_toggle_language(&self, context: Option<&ITfContext>) -> bool {
        self.shared.shift.get()
            && !self.shared.finishing()
            && !key_down(VK_CONTROL.0)
            && !key_down(VK_MENU.0)
            && !key_down(VK_LWIN.0)
            && !key_down(VK_RWIN.0)
            && self.ready_for_input(context)
            && self.allowed(context, false)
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
            if self
                .shared
                .context
                .borrow()
                .as_ref()
                .is_none_or(|current| Some(current) == context.as_ref())
            {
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
                if is_shift(wparam.0) {
                    let mut state = [0; 256];
                    self.shared.shift.set(
                        !self.shared.finishing()
                            && unsafe { GetKeyboardState(&mut state) }.is_ok()
                            && shift_alone(&state)
                            && self.ready_for_input(pic.as_ref()),
                    );
                }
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
        crate::com(|| Ok((is_shift(wparam.0) && self.can_toggle_language(pic.as_ref())).into()))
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
            // The scope read may have finished the language switch.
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
            if !is_shift(wparam.0) {
                return Ok(false.into());
            }
            let toggle = self.can_toggle_language(pic.as_ref());
            self.shared.shift.set(false);
            if !toggle {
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
                    finish(ec, &self.context, &self.shared, "", 0)
                }
                KeyDecision::UpdatePreedit(_) => {
                    set_preedit(ec, &self.context, &self.shared, &self.sink, &self.update)
                }
                KeyDecision::CommitAndEnd(text) => finish(
                    ec,
                    &self.context,
                    &self.shared,
                    text,
                    self.update.commit_cursor_back,
                ),
            };
            if result.is_ok()
                && self.epoch == self.shared.epoch.get()
                && self.update.preedit.is_empty()
                && let Some(tail) = self.shared.after_commit()
                && !tail.is_empty()
            {
                result = finish(ec, &self.context, &self.shared, &tail, 0);
            }
            if self.epoch == self.shared.epoch.get() {
                self.shared.editing.set(false);
                if result.is_ok()
                    && self.update.can_undo_learning
                    && self.shared.queue.borrow().is_empty()
                    && *self.shared.language.borrow() == Language::Chinese
                {
                    self.shared.learned_at.set(Some(Instant::now()));
                }
                self.shared.reconcile_activity(&self.update.preedit);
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
        shared.anchor.set(Some(rect));
        panel.show(rect, update);
    }
    Ok(())
}

fn finish(
    ec: u32,
    context: &ITfContext,
    shared: &Shared,
    text: &str,
    cursor_back: usize,
) -> windows_core::Result<()> {
    shared.anchor.set(None);
    if let Some(panel) = shared.panel() {
        panel.hide();
    }
    let text = utf16(text);
    let range = if let Some(composition) = shared.composition.take() {
        let range = unsafe { composition.GetRange() }?;
        unsafe {
            let result = range.SetText(ec, 0, &text);
            composition.EndComposition(ec)?;
            result?;
        }
        range
    } else if text.is_empty() {
        return Ok(());
    } else {
        let insert = context.cast::<ITfInsertAtSelection>()?;
        unsafe { insert.InsertTextAtSelection(ec, Default::default(), &text)? }
    };

    // The text has already been written. Only retry selection, never insertion.
    if let Some(prefix) = commit_prefix(&text, cursor_back)
        && select_after_prefix(ec, context, &range, prefix).is_ok()
    {
        return Ok(());
    }
    unsafe { range.Collapse(ec, TF_ANCHOR_END)? };
    set_selection(ec, context, &range)
}

fn commit_prefix(text: &[u16], cursor_back: usize) -> Option<&[u16]> {
    let offset = text.len().checked_sub(cursor_back)?;
    // Zero uses the normal end anchor; never split a surrogate pair.
    let next = text.get(offset)?;
    (!(0xdc00..=0xdfff).contains(next)).then_some(&text[..offset])
}

fn select_after_prefix(
    ec: u32,
    context: &ITfContext,
    range: &ITfRange,
    prefix: &[u16],
) -> windows_core::Result<()> {
    let caret = unsafe { range.Clone()? };
    if !prefix.is_empty() {
        // MOVESTART without IGNOREEND advances only within the inserted range.
        // A host may have shortened or normalized the text during insertion.
        let mut actual = vec![0; prefix.len()];
        let mut read = 0;
        unsafe { caret.GetText(ec, TF_TF_MOVESTART, &mut actual, &mut read)? };
        if read as usize != prefix.len() || actual != prefix {
            return Err(E_FAIL.into());
        }
    }
    unsafe { caret.Collapse(ec, TF_ANCHOR_START)? };
    set_selection(ec, context, &caret)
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
    let symbol = |plain, shifted| KeyKind::Char(if shift { shifted } else { plain });
    let kind = match VIRTUAL_KEY(u16::try_from(vk).unwrap_or_default()) {
        VK_BACK => KeyKind::Backspace,
        VK_ESCAPE => KeyKind::Escape,
        VK_SPACE => KeyKind::Space,
        VK_RETURN => KeyKind::Enter,
        VK_LEFT => KeyKind::Left,
        VK_RIGHT => KeyKind::Right,
        VK_UP => KeyKind::Up,
        VK_DOWN => KeyKind::Down,
        VK_DELETE => KeyKind::Delete,
        VK_PRIOR => KeyKind::PageUp,
        VK_NEXT => KeyKind::PageDown,
        VK_TAB => KeyKind::Tab,
        VK_OEM_1 => symbol(';', ':'),
        VK_OEM_PLUS => symbol('=', '+'),
        VK_OEM_COMMA => symbol(',', '<'),
        VK_OEM_MINUS => symbol('-', '_'),
        VK_OEM_PERIOD => symbol('.', '>'),
        VK_OEM_2 => symbol('/', '?'),
        VK_OEM_3 => symbol('`', '~'),
        VK_OEM_4 => symbol('[', '{'),
        VK_OEM_5 | VK_OEM_102 => symbol('\\', '|'),
        VK_OEM_6 => symbol(']', '}'),
        VK_OEM_7 => symbol('\'', '"'),
        VK_MULTIPLY => KeyKind::Char('*'),
        VK_ADD => KeyKind::Char('+'),
        VK_SEPARATOR => KeyKind::Char(','),
        VK_SUBTRACT => KeyKind::Char('-'),
        VK_DECIMAL => KeyKind::Char('.'),
        VK_DIVIDE => KeyKind::Char('/'),
        VK_OEM_NEC_EQUAL => KeyKind::Char('='),
        VIRTUAL_KEY(code) if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&code) => {
            KeyKind::Digit((code - VK_NUMPAD0.0) as u8)
        }
        VIRTUAL_KEY(0x30..=0x39) => {
            let n = vk as u8 - b'0';
            if shift {
                KeyKind::Char(b")!@#$%^&*("[usize::from(n)].into())
            } else {
                KeyKind::Digit(n)
            }
        }
        VIRTUAL_KEY(0x41..=0x5a) => {
            let upper = char::from(vk as u8);
            symbol(upper.to_ascii_lowercase(), upper)
        }
        _ => KeyKind::Other,
    };
    KeyRequest {
        kind,
        shift,
        ctrl,
        alt,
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

fn is_shift(vk: usize) -> bool {
    [VK_SHIFT, VK_LSHIFT, VK_RSHIFT]
        .iter()
        .any(|key| vk == usize::from(key.0))
}

fn shift_alone(state: &[u8; 256]) -> bool {
    state[VK_LSHIFT.0 as usize] & state[VK_RSHIFT.0 as usize] & 0x80 == 0
        && state
            .iter()
            .enumerate()
            .all(|(vk, bits)| bits & 0x80 == 0 || is_shift(vk))
}

impl InputSettings {
    fn predict(self, active: bool, key: &KeyRequest) -> Prediction {
        let kind = match key.kind {
            KeyKind::Char(' '..='~') | KeyKind::Digit(0..=9) | KeyKind::Space
                if self.full_width =>
            {
                PreviewKey::Char
            }
            KeyKind::Char(ch) if ch.is_ascii_punctuation() => {
                if self.chinese_punctuation && ",.?!:;\"'()[]<>\\^_~$".contains(ch) {
                    PreviewKey::Char
                } else {
                    PreviewKey::Editing
                }
            }
            KeyKind::Char('A'..='Z') => PreviewKey::Editing,
            KeyKind::Tab if self.page_tab => PreviewKey::Editing,
            _ if key.shift => PreviewKey::Other,
            KeyKind::Char('a'..='z') => PreviewKey::Char,
            KeyKind::PageUp | KeyKind::PageDown if self.page_pgup_pgdn => PreviewKey::Editing,
            KeyKind::Up
            | KeyKind::Down
            | KeyKind::Left
            | KeyKind::Right
            | KeyKind::Digit(0..=9)
            | KeyKind::PanelPageUp
            | KeyKind::PanelPageDown
            | KeyKind::Delete => PreviewKey::Editing,
            KeyKind::Backspace => PreviewKey::Backspace,
            KeyKind::Escape => PreviewKey::Escape,
            KeyKind::Space => PreviewKey::Space,
            KeyKind::Enter => PreviewKey::Enter,
            _ => PreviewKey::Other,
        };
        let modifiers = KeyModifiers {
            ctrl: key.ctrl,
            alt: key.alt,
        };
        if !preview_eaten(true, !active, kind, modifiers) {
            Prediction::Pass
        } else if !active && !self.full_width && matches!(key.kind, KeyKind::Char('.' | ':')) {
            Prediction::CheckDigit
        } else {
            Prediction::Eat
        }
    }

    // Predict only definite transitions while replies are in flight. Selection,
    // segment edits and navigation remain active until the engine says otherwise.
    fn active_after(self, active: bool, kind: KeyKind) -> bool {
        match kind {
            KeyKind::Char('a'..='z') => active || !self.full_width,
            KeyKind::Char('A'..='Z' | ';' | '\'') => active,
            KeyKind::Char('-' | '=') => active && self.page_minus_equal,
            KeyKind::Char(',' | '.') => active && self.page_comma_period,
            KeyKind::Char('[' | ']') => active && (self.page_brackets || self.bracket_select),
            KeyKind::Char(_) | KeyKind::Escape | KeyKind::Enter => false,
            _ => active,
        }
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
    fn numeric_separator_bypass_is_local_and_only_applies_when_idle() {
        let shared = Shared::default();
        let chinese = InputSettings {
            chinese_punctuation: true,
            ..Default::default()
        };
        for (vk, shift) in [
            (VK_OEM_PERIOD, false),
            (VK_DECIMAL, false),
            (VK_OEM_1, true),
        ] {
            let key = map_virtual_key(vk.0.into(), shift, false, false);
            assert_eq!(chinese.predict(false, &key), Prediction::CheckDigit);
            assert_eq!(chinese.predict(true, &key), Prediction::Eat);
            assert_eq!(
                InputSettings::default().predict(false, &key),
                Prediction::Pass
            );
        }
        assert!(!shared.accepts(Scope::AfterDigit));
        assert!(!shared.accepts(Scope::Unavailable));
        assert!(shared.accepts(Scope::Allowed));
    }

    #[test]
    fn handshake_and_updates_refresh_settings_until_idle_focus_loss() {
        let _lock = crate::tests::COM_TEST.lock().unwrap();
        let name = unique_pipe_name("Snapshot");
        let ready = AtomicBool::new(false);
        let connects = AtomicU32::new(0);
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_hold(&name, &ready, &connects));
            wait_ready(&server, &ready);
            let tip = TextService::production();
            let shared = tip.shared.clone();
            let sink: ITfCompositionSink = tip.into();
            let deliver = |connection, decision, update| {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send(Reply {
                    connection,
                    decision,
                    update,
                })
                .unwrap();
                shared.waiting.replace(Some(rx));
                shared.notify(&sink, None);
            };
            let mut connection = Connection::new(&name);
            connection.activate_session();
            let crate::ClientResponse::Update(initial) = crate::protocol::parse_response(
                br#"{"op":"update","v":1,"id":1,"preedit":"","candidates":[],"commit":null,
                    "consumed":false,"chinese_punctuation":true,"auto_pair_punctuation":true,
                    "page_pgup_pgdn":false,"page_minus_equal":false,"page_comma_period":true,
                    "page_brackets":true,"page_tab":true,"bracket_select":false,
                    "second_third_semicolon_quote":true}"#,
            )
            .unwrap() else {
                panic!("missing handshake update")
            };
            deliver(connection, None, initial);
            assert_eq!(
                shared.settings.get(),
                InputSettings {
                    chinese_punctuation: true,
                    full_width: false,
                    auto_pair_punctuation: true,
                    page_pgup_pgdn: false,
                    page_minus_equal: false,
                    page_comma_period: true,
                    page_brackets: true,
                    page_tab: true,
                    bracket_select: false,
                    second_third_semicolon_quote: true,
                }
            );
            deliver(
                shared.idle.take().unwrap(),
                Some(KeyDecision::UpdatePreedit(String::new())),
                CompositionUpdate {
                    consumed: true,
                    full_width: true,
                    ..Default::default()
                },
            );
            assert_eq!(
                shared.settings.get(),
                InputSettings {
                    full_width: true,
                    ..Default::default()
                }
            );
            let keys: ITfKeyEventSink = sink.cast().unwrap();
            unsafe { keys.OnSetFocus(false) }.unwrap();
            assert_eq!(shared.settings.get(), InputSettings::default());
            assert!(shared.idle.borrow().is_none());
            server.join().unwrap();
        });
    }

    #[test]
    fn idle_shift_resets_once_before_the_next_chinese_key() {
        let name = unique_pipe_name("ShiftReset");
        let ready = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let replies = [
            br#"{"op":"update","v":1,"id":1,"preedit":"","candidates":[],"commit":null,"consumed":false}"#.as_slice(),
            br#"{"op":"update","v":1,"id":2,"preedit":"","candidates":[],"commit":"\u201c","consumed":true}"#,
            br#"{"op":"update","v":1,"id":3,"preedit":"","candidates":[],"commit":"\u201d","consumed":true}"#,
        ].map(|json| crate::protocol::encode_frame(json).unwrap());
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_script(&name, &ready, &seen, &replies));
            wait_ready(&server, &ready);
            let shared = Shared::default();
            let mut connection = Connection::new(&name);
            connection.activate_session();
            shared.idle.replace(Some(connection));
            assert!(shared.toggle_language());
            assert_eq!(*shared.language.borrow(), Language::English);
            assert!(shared.toggle_language());
            assert_eq!(*shared.language.borrow(), Language::Chinese);
            let mut connection = shared.idle.take().unwrap();
            let quote = map_virtual_key(VK_OEM_7.0.into(), true, false, false);
            for (ctrl, alt) in [(true, false), (false, true)] {
                assert_eq!(
                    connection.handle_key(KeyRequest { ctrl, alt, ..quote }),
                    KeyDecision::ReturnToHost
                );
            }
            for mark in ["\u{201c}", "\u{201d}"] {
                assert_eq!(
                    connection.handle_key(quote),
                    KeyDecision::CommitAndEnd(mark.into())
                );
            }
            connection.end_session();
            server.join().unwrap();
        });
        let requests = String::from_utf8(seen.into_inner().unwrap()).unwrap();
        assert_eq!(requests.matches("\"op\":\"reset\"").count(), 1);
        assert_eq!(requests.matches("\"op\":\"key\"").count(), 2);
        assert!(
            requests.find("\"op\":\"reset\"").unwrap() < requests.find("\"op\":\"key\"").unwrap()
        );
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
    fn context_action_requires_a_live_row_and_cannot_commit_a_reply() {
        let name = unique_pipe_name("Menu");
        let ready = AtomicBool::new(false);
        let seen = Mutex::new(Vec::new());
        let replies=[
            r#"{"op":"update","v":1,"id":1,"preedit":"s","candidates":[{"text":"時","can_pin":true}],"commit":null,"consumed":true}"#,
            r#"{"op":"update","v":1,"id":2,"preedit":"s","candidates":[{"text":"時","pinned":true}],"commit":null,"consumed":true}"#,
            r#"{"op":"update","v":1,"id":3,"preedit":"","candidates":[],"commit":"unexpected","consumed":true}"#,
        ].map(|json|crate::protocol::encode_frame(json.as_bytes()).unwrap());
        thread::scope(|scope| {
            let server = scope.spawn(|| stub_script(&name, &ready, &seen, &replies));
            wait_ready(&server, &ready);
            let mut connection = Connection::new(&name);
            connection.activate_session();
            let key = |kind| KeyRequest {
                kind,
                shift: false,
                ctrl: false,
                alt: false,
            };
            assert_eq!(
                connection.handle_key(key(KeyKind::Char('s'))),
                KeyDecision::UpdatePreedit("s".into())
            );
            for request in [
                key(KeyKind::Pin(0)),
                key(KeyKind::Pin(2)),
                key(KeyKind::Unpin(1)),
                key(KeyKind::Forget(1)),
                KeyRequest {
                    ctrl: true,
                    ..key(KeyKind::Pin(1))
                },
                KeyRequest {
                    alt: true,
                    ..key(KeyKind::Pin(1))
                },
                key(KeyKind::Pin(1)),
            ] {
                assert_eq!(connection.handle_key(request), KeyDecision::ReturnToHost);
                assert!(connection.session_open());
            }
            assert_eq!(
                connection.handle_key(key(KeyKind::Unpin(1))),
                KeyDecision::ReturnToHost
            );
            assert!(!connection.session_open());
            server.join().unwrap();
        });
        let bytes = seen.lock().unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(text.matches("\"kind\":\"pin\"").count(), 1);
        assert_eq!(text.matches("\"kind\":\"unpin\"").count(), 1);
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
        assert_eq!(
            InputSettings::default().predict(true, &space),
            Prediction::Pass
        );
    }

    #[test]
    fn punctuation_and_keypad_preserve_raw_keys_and_modifiers() {
        let key = |vk, shift| map_virtual_key(vk, shift, false, false);
        for (n, shifted) in ")!@#$%^&*(".chars().enumerate() {
            let top = 0x30 + n as u32;
            assert_eq!(key(top, false).kind, KeyKind::Digit(n as u8));
            assert_eq!(key(0x60 + n as u32, false).kind, KeyKind::Digit(n as u8));
            assert_eq!(key(top, true).kind, KeyKind::Char(shifted));
            assert!(key(top, true).shift);
        }
        for (vk, plain, shifted) in [
            (0xba, ';', ':'),
            (0xbb, '=', '+'),
            (0xbc, ',', '<'),
            (0xbd, '-', '_'),
            (0xbe, '.', '>'),
            (0xbf, '/', '?'),
            (0xc0, '`', '~'),
            (0xdb, '[', '{'),
            (0xdc, '\\', '|'),
            (0xdd, ']', '}'),
            (0xde, '\'', '"'),
            (0xe2, '\\', '|'),
        ] {
            assert_eq!(key(vk, false).kind, KeyKind::Char(plain));
            assert_eq!(key(vk, true).kind, KeyKind::Char(shifted));
            assert!(key(vk, true).shift);
        }
        for (vk, ch) in (0x6a..=0x6f).zip("*+,-./".chars()) {
            assert_eq!(key(vk, false).kind, KeyKind::Char(ch));
        }
        assert_eq!(key(0x21, false).kind, KeyKind::PageUp);
        assert_eq!(key(0x22, false).kind, KeyKind::PageDown);
        assert_eq!(key(0x28, false).kind, KeyKind::Down);
    }

    #[test]
    fn idle_and_composing_predictions_cover_printable_ascii() {
        let plain = InputSettings::default();
        let chinese = InputSettings {
            chinese_punctuation: true,
            ..plain
        };
        let wide = InputSettings {
            full_width: true,
            ..plain
        };
        let mut printable = std::collections::BTreeSet::new();
        for vk in 0..=0xff {
            for shift in [false, true] {
                let key = map_virtual_key(vk, shift, false, false);
                let ch = match key.kind {
                    KeyKind::Char(ch) => ch,
                    KeyKind::Space => ' ',
                    KeyKind::Digit(n) => char::from(b'0' + n),
                    _ => continue,
                };
                printable.insert(ch);
                assert_eq!(wide.predict(false, &key), Prediction::Eat, "{key:?}");
                assert!(!wide.active_after(false, key.kind));
                let unconfigured = if ch.is_ascii_lowercase() {
                    Prediction::Eat
                } else {
                    Prediction::Pass
                };
                assert_eq!(plain.predict(false, &key), unconfigured, "{key:?}");
                let expected = match ch {
                    '.' | ':' => Prediction::CheckDigit,
                    _ if ",?!;\"'()[]<>\\^_~$".contains(ch) => Prediction::Eat,
                    _ => unconfigured,
                };
                assert_eq!(chinese.predict(false, &key), expected, "{key:?}");
                if ch.is_ascii_punctuation() {
                    assert_eq!(plain.predict(true, &key), Prediction::Eat);
                    assert_eq!(chinese.predict(true, &key), Prediction::Eat);
                    assert!(!chinese.active_after(false, key.kind));
                    assert_eq!(chinese.active_after(true, key.kind), ";-=[]'".contains(ch));
                }
                for (ctrl, alt) in [(true, false), (false, true)] {
                    let shortcut = KeyRequest { ctrl, alt, ..key };
                    assert_eq!(wide.predict(false, &shortcut), Prediction::Pass);
                    assert_eq!(chinese.predict(true, &shortcut), Prediction::Pass);
                }
            }
        }
        assert_eq!(printable, (' '..='~').collect());
        for vk in [VK_LEFT, VK_RETURN, VK_DELETE, VK_BACK, VK_PRIOR] {
            let key = map_virtual_key(vk.0.into(), true, false, false);
            assert_eq!(wide.predict(true, &key), Prediction::Pass);
        }
    }

    #[test]
    fn pending_undo_does_not_wait_for_a_nonexistent_edit_before_switching_language() {
        let shared = Shared::default();
        shared.learned_at.set(Some(Instant::now()));
        shared.pending.set(Some(KeyRequest {
            kind: KeyKind::UndoLearning,
            ctrl: false,
            alt: false,
            shift: false,
        }));
        assert!(shared.toggle_language());
        assert_eq!(*shared.language.borrow(), Language::English);
        assert_eq!(shared.learned_at.get(), None);
        assert!(shared.toggle_language());
        assert_eq!(*shared.language.borrow(), Language::Chinese);
        assert!(shared.queue.borrow().is_empty());
    }

    #[test]
    fn idle_backspace_observes_learning_once_and_always_belongs_to_the_host() {
        let shared = Shared::default();
        let back = map_virtual_key(0x08, false, false, false);
        for key in [
            back,
            KeyRequest { ctrl: true, ..back },
            KeyRequest { alt: true, ..back },
            KeyRequest {
                shift: true,
                ..back
            },
            KeyRequest {
                kind: KeyKind::Left,
                ..back
            },
        ] {
            shared.learned_at.set(Some(Instant::now()));
            assert_eq!(shared.take_learning_signal(&key, false), key == back);
            assert!(!shared.take_learning_signal(&back, false));
            assert_eq!(shared.settings.get().predict(false, &key), Prediction::Pass);
        }
        shared.learned_at.set(Some(Instant::now()));
        assert!(!shared.take_learning_signal(&back, true));
        shared
            .learned_at
            .set(Some(Instant::now() - Duration::from_secs(4)));
        assert!(!shared.take_learning_signal(&back, false));
        shared.learned_at.set(Some(Instant::now()));
        shared.reset();
        assert!(!shared.take_learning_signal(&back, false));
    }

    #[test]
    fn v_operators_keep_in_flight_numeric_keys_active() {
        for code in ["v(12+3)*4/2", "v2026-12-31", "v123.45", "v12:20"] {
            let shared = Shared::default();
            shared
                .pending
                .set(Some(map_virtual_key(0x56, false, false, false)));
            for ch in code[1..].chars() {
                let key = KeyRequest {
                    kind: ch
                        .to_digit(10)
                        .map_or(KeyKind::Char(ch), |n| KeyKind::Digit(n as u8)),
                    shift: matches!(ch, ':' | '+' | '(' | ')' | '*'),
                    ctrl: false,
                    alt: false,
                };
                assert!(shared.enqueue(key));
                assert!(shared.active.get(), "{code} {ch}");
            }
        }
    }

    #[test]
    fn shifted_letters_only_extend_a_composition_and_addresses_survive_queued_keys() {
        let settings = InputSettings::default();
        let key = map_virtual_key(0x43, true, false, false);
        assert_eq!(settings.predict(false, &key), Prediction::Pass);
        assert_eq!(settings.predict(true, &key), Prediction::Eat);
        for (ctrl, alt) in [(true, false), (false, true)] {
            assert_eq!(
                settings.predict(true, &KeyRequest { ctrl, alt, ..key }),
                Prediction::Pass
            );
        }
        for code in [
            "https://example.org/a?b=1",
            "www.3.org",
            "a@b.cn",
            "xiaoCase",
            "iPhone",
        ] {
            let shared = Shared::default();
            let mut keys = code.chars().map(|ch| KeyRequest {
                kind: ch
                    .to_digit(10)
                    .map_or(KeyKind::Char(ch), |n| KeyKind::Digit(n as u8)),
                shift: ch.is_ascii_uppercase() || matches!(ch, ':' | '?' | '@'),
                ctrl: false,
                alt: false,
            });
            shared.pending.set(keys.next());
            shared.active.set(true);
            for key in keys {
                assert_eq!(
                    settings.predict(shared.active.get(), &key),
                    Prediction::Eat,
                    "{code} {key:?}"
                );
                assert!(shared.enqueue(key));
                assert!(shared.active.get(), "{code} {key:?}");
            }
            assert!(shared.enqueue(map_virtual_key(0x0d, false, false, false)));
            assert!(!shared.active.get());
        }
    }

    #[test]
    fn physical_paging_is_opt_in_per_group_and_only_during_composition() {
        for bits in 0..4 {
            let pages = bits & 1 != 0;
            let tab = bits & 2 != 0;
            let settings = InputSettings {
                page_pgup_pgdn: pages,
                page_tab: tab,
                ..Default::default()
            };
            for (vk, kind, shift, enabled) in [
                (VK_PRIOR, KeyKind::PageUp, false, pages),
                (VK_NEXT, KeyKind::PageDown, false, pages),
                (VK_PRIOR, KeyKind::PageUp, true, false),
                (VK_NEXT, KeyKind::PageDown, true, false),
                (VK_TAB, KeyKind::Tab, false, tab),
                (VK_TAB, KeyKind::Tab, true, tab),
            ] {
                let key = map_virtual_key(vk.0.into(), shift, false, false);
                assert_eq!((key.kind, key.shift), (kind, shift));
                assert_eq!(settings.predict(false, &key), Prediction::Pass);
                assert_eq!(
                    settings.predict(true, &key),
                    if enabled {
                        Prediction::Eat
                    } else {
                        Prediction::Pass
                    }
                );
                for (ctrl, alt) in [(true, false), (false, true)] {
                    let shortcut = map_virtual_key(vk.0.into(), shift, ctrl, alt);
                    assert_eq!(settings.predict(true, &shortcut), Prediction::Pass);
                }
            }
        }
    }

    #[test]
    fn punctuation_bindings_keep_raw_characters_and_predict_the_next_digit() {
        let defaults = InputSettings::default();
        let plain = InputSettings {
            page_minus_equal: false,
            bracket_select: false,
            ..defaults
        };
        let alternate = InputSettings {
            page_pgup_pgdn: false,
            page_comma_period: true,
            page_brackets: true,
            second_third_semicolon_quote: true,
            ..plain
        };
        let digit = map_virtual_key(0x31, false, false, false);
        for (settings, editing) in [(defaults, "-=[];'"), (plain, ";'"), (alternate, ",.[];'")] {
            let shared = Shared::default();
            shared.settings.set(settings);
            for (vk, ch) in [
                (VK_OEM_MINUS, '-'),
                (VK_OEM_PLUS, '='),
                (VK_OEM_COMMA, ','),
                (VK_OEM_PERIOD, '.'),
                (VK_OEM_4, '['),
                (VK_OEM_6, ']'),
                (VK_OEM_1, ';'),
                (VK_OEM_7, '\''),
            ] {
                let key = map_virtual_key(vk.0.into(), false, false, false);
                assert_eq!(key.kind, KeyKind::Char(ch));
                assert_eq!(settings.predict(false, &key), Prediction::Pass);
                assert_eq!(settings.predict(true, &key), Prediction::Eat);
                shared.pending.set(Some(key));
                shared.reconcile_activity("shi");
                assert_eq!(
                    settings.predict(shared.active.get(), &digit) == Prediction::Eat,
                    editing.contains(ch),
                    "{settings:?} {ch}"
                );
            }
        }
    }

    #[test]
    fn page_keys_do_not_change_a_pending_address_prefix() {
        let shared = Shared::default();
        shared.visible.replace("www".into());
        let key = |vk: VIRTUAL_KEY| map_virtual_key(vk.0.into(), false, false, false);
        shared.pending.set(Some(key(VK_OEM_MINUS)));
        assert!(shared.enqueue(key(VK_OEM_PERIOD)));
        assert_eq!(
            shared
                .settings
                .get()
                .predict(shared.active.get(), &key(VK_NUMPAD9)),
            Prediction::Eat
        );
        shared.settings.set(InputSettings {
            page_comma_period: true,
            page_minus_equal: false,
            bracket_select: false,
            second_third_semicolon_quote: true,
            ..Default::default()
        });
        shared.visible.replace("https://example.org/".into());
        for vk in [
            VK_OEM_4,
            VK_OEM_6,
            VK_OEM_PLUS,
            VK_OEM_MINUS,
            VK_OEM_1,
            VK_OEM_7,
        ] {
            assert!(shared.enqueue(key(vk)));
            assert!(shared.active.get());
        }
    }

    #[test]
    fn in_flight_punctuation_does_not_start_a_phantom_composition() {
        let shared = Shared::default();
        shared.settings.set(InputSettings {
            chinese_punctuation: true,
            ..Default::default()
        });
        let key = |vk| map_virtual_key(vk, false, false, false);
        shared.pending.set(Some(key(0x4e)));
        assert!(shared.enqueue(key(0x49)));
        assert!(shared.active.get());
        assert!(shared.enqueue(key(0xba)));
        assert!(shared.active.get());
        assert!(shared.enqueue(key(0xbe)));
        shared.reconcile_activity("n");
        assert!(!shared.active.get());
        let digit = key(0x33);
        assert_eq!(
            shared.settings.get().predict(shared.active.get(), &digit),
            Prediction::Pass
        );
        assert!(shared.toggle_language());
        assert!(shared.finishing());
        assert!(shared.defer_literal("x"));
        assert_eq!(
            shared.queue.borrow().back().unwrap().kind,
            KeyKind::Char('.')
        );
        assert_eq!(shared.after_commit(), None);
        shared.queue.borrow_mut().clear();
        shared.pending.set(None);
        assert_eq!(shared.after_commit().as_deref(), Some("x"));
    }

    #[test]
    fn shift_with_a_held_key_is_not_a_language_toggle() {
        let mut state = [0; 256];
        state[VK_SHIFT.0 as usize] = 0x80;
        state[VK_LSHIFT.0 as usize] = 0x80;
        state[VK_CAPITAL.0 as usize] = 1;
        assert!(shift_alone(&state));
        for vk in [0x31, 0x41, 0xba, 0xde, 0x11, 0x12, 0x5b, 0x5c, 0xa1] {
            state[vk] = 0x80;
            assert!(!shift_alone(&state));
            state[vk] = 0;
        }
    }

    #[test]
    fn commit_cursor_stays_within_the_inserted_utf16_text() {
        let pair = utf16("\u{ff08}\u{ff09}");
        assert_eq!(commit_prefix(&pair, 1), Some(&[0xff08][..]));
        let text = utf16("\u{4f60}\u{20000}()");
        assert_eq!(commit_prefix(&text, 1), Some(&text[..4]));
        assert_eq!(commit_prefix(&text, 2), Some(&text[..3]));
        assert_eq!(commit_prefix(&text, 3), None); // between surrogate halves
        assert_eq!(commit_prefix(&text, 4), Some(&text[..1]));
        assert_eq!(commit_prefix(&text, 5), Some(&[][..]));
        for back in [0, 6, usize::MAX] {
            assert_eq!(commit_prefix(&text, back), None);
        }
        assert_eq!(commit_prefix(&[], 0), None);
        assert_eq!(commit_prefix(&[], 1), None);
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
