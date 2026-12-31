//! A small, apartment-local Win32 popup. No secondary UI loop or focus transfer.
use crate::{CompositionUpdate, KeyKind, registration::module};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use windows::{
    Win32::{
        Foundation::{
            COLORREF, ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND,
            LPARAM, LRESULT, RECT, SIZE, SetLastError, WPARAM,
        },
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
    core::{Owned, PCWSTR, Result, w},
};

pub(super) const READY: u32 = WM_APP + 0x171;
pub(super) const CLASS: PCWSTR = w!("Graver.Candidates.91A1DA98");
const INK: COLORREF = COLORREF(0x352820);
const ACTIVE: COLORREF = COLORREF(0x855500);
const PAPER: COLORREF = COLORREF(0xffffff);

struct Label {
    rect: RECT,
    text: Vec<u16>,
    key: Option<KeyKind>,
    selected: bool,
}

#[derive(Default)]
struct Layout {
    labels: Vec<Label>,
    size: SIZE,
    font: Owned<HFONT>,
}

struct OnDrop<F: FnMut()>(F);

impl<F: FnMut()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

struct Surface {
    layout: RefCell<Layout>,
    callback: Box<dyn Fn(Option<KeyKind>)>,
}

pub(super) struct Panel {
    pub hwnd: HWND,
    _class: ClassLease,
    surface: Rc<Surface>,
}

// Count pending creations as well as live windows. Both CreateWindowExW and
// DestroyWindow can reenter this DLL, so neither may run under the class lock.
struct ClassLease {
    name: PCWSTR,
    instance: HINSTANCE,
    users: &'static Mutex<usize>,
}

impl ClassLease {
    fn acquire(name: PCWSTR, users: &'static Mutex<usize>) -> Result<Self> {
        let instance = HINSTANCE(module()?.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        let mut count = users.lock().unwrap_or_else(|e| e.into_inner());
        if *count == 0 && unsafe { RegisterClassW(&class) } == 0 {
            // A failed unregister may have left our class behind. Never attach
            // Surface pointers to an unrelated class with the same name.
            let error = unsafe { GetLastError() };
            let mut existing = WNDCLASSW::default();
            if error != ERROR_CLASS_ALREADY_EXISTS
                || unsafe { GetClassInfoW(Some(instance), name, &mut existing) }.is_err()
                || existing.hInstance != instance
                || existing.lpfnWndProc.map(|proc| proc as *const ())
                    != Some(window_proc as *const ())
            {
                return Err(error.into());
            }
        }
        *count += 1;
        Ok(Self {
            name,
            instance,
            users,
        })
    }
}

impl Drop for ClassLease {
    fn drop(&mut self) {
        let mut count = self.users.lock().unwrap_or_else(|e| e.into_inner());
        *count -= 1;
        if *count == 0 {
            unsafe {
                let _ = UnregisterClassW(self.name, Some(self.instance));
            }
        }
    }
}

fn place(anchor: RECT, area: RECT, size: SIZE) -> Option<RECT> {
    if anchor.right < anchor.left
        || anchor.bottom < anchor.top
        || size.cx <= 0
        || size.cy <= 0
        || size.cx > area.right.saturating_sub(area.left)
        || size.cy > area.bottom.saturating_sub(area.top)
    {
        return None;
    }
    let left = anchor
        .left
        .clamp(area.left, area.right.saturating_sub(size.cx));
    let max_top = area.bottom.saturating_sub(size.cy);
    let below = anchor.bottom.saturating_add(3);
    let top = if below <= max_top {
        below
    } else {
        anchor.top.saturating_sub(size.cy).saturating_sub(3)
    }
    .clamp(area.top, max_top);
    Some(RECT {
        left,
        top,
        right: left.saturating_add(size.cx),
        bottom: top.saturating_add(size.cy),
    })
}

impl Panel {
    pub fn new(callback: impl Fn(Option<KeyKind>) + 'static) -> Result<Self> {
        static USERS: Mutex<usize> = Mutex::new(0);
        Self::create(ClassLease::acquire(CLASS, &USERS)?, callback)
    }

    fn create(class: ClassLease, callback: impl Fn(Option<KeyKind>) + 'static) -> Result<Self> {
        let surface = Rc::new(Surface {
            layout: RefCell::new(Layout::default()),
            callback: Box::new(callback),
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.name,
                w!("Graver"),
                WS_POPUP | WS_BORDER,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.instance),
                None,
            )?;
            // A zero return also means success when the previous value was zero.
            let ptr = Rc::into_raw(surface.clone());
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as _) == 0
                && GetLastError() != ERROR_SUCCESS
            {
                let error = windows::core::Error::from_thread();
                drop(Rc::from_raw(ptr));
                let _ = DestroyWindow(hwnd);
                return Err(error);
            }
            Ok(Self {
                hwnd,
                _class: class,
                surface,
            })
        }
    }

    pub fn hide(&self) {
        if let Ok(mut layout) = self.surface.layout.try_borrow_mut() {
            *layout = Layout::default();
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn show(&self, anchor: RECT, update: &CompositionUpdate) {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut y) = (96, 96);
        unsafe {
            let monitor = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return self.hide();
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
            let Some(layout) = arrange(
                self.hwnd,
                update,
                dpi,
                info.rcWork
                    .right
                    .saturating_sub(info.rcWork.left)
                    .saturating_sub(4),
            ) else {
                return self.hide();
            };
            let Some(rect) = place(
                anchor,
                info.rcWork,
                SIZE {
                    cx: layout.size.cx.saturating_add(2),
                    cy: layout.size.cy.saturating_add(2),
                },
            ) else {
                return self.hide();
            };
            let Ok(mut current) = self.surface.layout.try_borrow_mut() else {
                return self.hide();
            };
            *current = layout;
            drop(current);
            if SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right.saturating_sub(rect.left),
                rect.bottom.saturating_sub(rect.top),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .is_err()
            {
                return self.hide();
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = UpdateWindow(self.hwnd);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            let attached = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const Surface;
            if std::ptr::eq(attached, Rc::as_ptr(&self.surface)) {
                detach(self.hwnd);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

// The window owns one Rc until Panel::drop or an earlier WM_NCDESTROY.
unsafe fn detach(hwnd: HWND) {
    let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *const Surface;
    if !ptr.is_null() {
        unsafe { drop(Rc::from_raw(ptr)) };
    }
}

fn select_font(dc: HDC, font: HFONT) -> Option<impl Drop> {
    if dc.is_invalid() || font.is_invalid() {
        return None;
    }
    unsafe {
        // WM_PRINTCLIENT lends us a DC: restore colors and background mode too.
        let saved = SaveDC(dc);
        if saved == 0 {
            return None;
        }
        let restore = OnDrop(move || {
            let _ = RestoreDC(dc, saved);
        });
        if SelectObject(dc, font.into()).is_invalid() {
            return None;
        }
        Some(restore)
    }
}

fn page_keys(update: &CompositionUpdate) -> (Option<KeyKind>, Option<KeyKind>) {
    // Older peers always support physical paging but don't know panel_page_*.
    let (previous, next) = if update.page_pgup_pgdn {
        (KeyKind::PageUp, KeyKind::PageDown)
    } else {
        (KeyKind::PanelPageUp, KeyKind::PanelPageDown)
    };
    (
        (update.page > 0).then_some(previous),
        (update.page.saturating_add(1) < update.pages).then_some(next),
    )
}

fn arrange(hwnd: HWND, update: &CompositionUpdate, dpi: u32, max_width: i32) -> Option<Layout> {
    let px = |n: i32| (n * dpi.clamp(72, 480) as i32 + 48) / 96;
    // Leave room for the preedit between the left inset and paging controls.
    if max_width <= px(10) + px(110) {
        return None;
    }
    let dc = unsafe { GetDC(Some(hwnd)) };
    if dc.is_invalid() {
        return None;
    }
    let _release = OnDrop(|| unsafe {
        ReleaseDC(Some(hwnd), dc);
    });
    let font = unsafe {
        Owned::new(CreateFontW(
            -px(16),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Microsoft YaHei UI"),
        ))
    };
    let _restore = select_font(dc, *font)?;
    let measure = |text: &[u16]| {
        let mut size = SIZE::default();
        (unsafe { GetTextExtentPoint32W(dc, text, &mut size) }.as_bool() && size.cx >= 0)
            .then(|| size.cx.saturating_add(px(18)))
    };
    let mut labels = Vec::new();
    let row = px(30);
    let (mut x, mut top) = (px(4), row);
    let mut code: Vec<u16> = update.preedit.encode_utf16().collect();
    code.insert(update.cursor.min(code.len()), b'|' as u16);
    let comment = update
        .comments
        .get(update.selected)
        .map_or("", String::as_str);
    if !comment.is_empty() && comment != update.preedit {
        code.extend(format!("    {comment}").encode_utf16());
    }
    if update.v_mode {
        let hint = if update.number_select {
            "    数字选词"
        } else {
            "    上下键后数字选词"
        };
        code.extend(hint.encode_utf16());
    }
    let mut width = measure(&code)?
        .saturating_add(px(122))
        .max(px(214))
        .min(max_width);
    for (index, word) in update.candidates.iter().enumerate() {
        let text: Vec<_> = format!("{}. {word}", index + 1).encode_utf16().collect();
        let span = measure(&text)?.min(max_width - px(8));
        if (update.vertical && index > 0)
            || x.saturating_add(span).saturating_add(px(4)) > max_width
        {
            top = top.saturating_add(row);
            x = px(4);
        }
        let rect = RECT {
            left: x,
            top,
            right: x.saturating_add(span),
            bottom: top.saturating_add(row),
        };
        let number = u8::try_from(index + 1).ok()?;
        labels.push(Label {
            rect,
            text,
            selected: index == update.selected,
            key: Some(if update.v_mode {
                KeyKind::Choose(number)
            } else {
                KeyKind::Digit(number)
            }),
        });
        x = rect.right;
        width = width.max(x.saturating_add(px(4))).min(max_width);
    }
    let mut header = |left, right, text, key| {
        labels.push(Label {
            rect: RECT {
                left,
                right,
                top: 0,
                bottom: row,
            },
            text,
            key,
            selected: false,
        })
    };
    header(px(10), width - px(110), code, None);
    let page = update.page.saturating_add(1);
    if update.pages > 0 {
        header(
            width - px(110),
            width - px(50),
            format!("{page}/{}", update.pages).encode_utf16().collect(),
            None,
        );
    }
    let (previous, next) = page_keys(update);
    if previous.is_some() {
        header(width - px(50), width - px(26), vec![0x2039], previous);
    }
    if next.is_some() {
        header(width - px(26), width - px(2), vec![0x203a], next);
    }
    Some(Layout {
        labels,
        font,
        size: SIZE {
            cx: width,
            cy: top.saturating_add(row).saturating_add(px(4)),
        },
    })
}

fn draw(dc: HDC, area: RECT, surface: &Surface) {
    let Ok(mut layout) = surface.layout.try_borrow_mut() else {
        return;
    };
    let Some(_restore) = select_font(dc, *layout.font) else {
        return;
    };
    let width = layout.size.cx;
    unsafe {
        let paper = Owned::new(CreateSolidBrush(PAPER));
        let accent = Owned::new(CreateSolidBrush(ACTIVE));
        if paper.is_invalid() || accent.is_invalid() {
            return;
        }
        FillRect(dc, &area, *paper);
        SetBkMode(dc, TRANSPARENT);
        for label in &mut layout.labels {
            if label.selected {
                FillRect(dc, &label.rect, *accent);
            }
            SetTextColor(dc, if label.selected { PAPER } else { INK });
            let mut rect = label.rect;
            let align = if label.rect.top == 0 && label.rect.left < width / 3 {
                DT_LEFT
            } else {
                DT_CENTER
            };
            DrawTextW(
                dc,
                &mut label.text,
                &mut rect,
                align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    crate::guard(LRESULT(0), || {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Surface;
        if !ptr.is_null() {
            // Keep the surface alive across callbacks that may destroy the panel.
            let surface = unsafe {
                Rc::increment_strong_count(ptr);
                Rc::from_raw(ptr)
            };
            match msg {
                WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                WM_ERASEBKGND => return LRESULT(1),
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    unsafe {
                        let dc = BeginPaint(hwnd, &mut ps);
                        let _end = OnDrop(|| {
                            let _ = EndPaint(hwnd, &ps);
                        });
                        if !dc.is_invalid() {
                            draw(dc, ps.rcPaint, &surface);
                        }
                    }
                    return LRESULT(0);
                }
                WM_PRINTCLIENT => {
                    let mut area = RECT::default();
                    if unsafe { GetClientRect(hwnd, &mut area) }.is_ok() {
                        draw(HDC(w.0 as _), area, &surface);
                    }
                    return LRESULT(0);
                }
                READY => {
                    (surface.callback)(None);
                    return LRESULT(0);
                }
                WM_LBUTTONUP => {
                    let x = l.0 as i16 as i32;
                    let y = (l.0 >> 16) as i16 as i32;
                    let key = surface.layout.try_borrow().ok().and_then(|layout| {
                        layout
                            .labels
                            .iter()
                            .find(|label| {
                                let r = label.rect;
                                (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
                            })
                            .and_then(|label| label.key)
                    });
                    if key.is_some() {
                        (surface.callback)(key);
                    }
                    return LRESULT(0);
                }
                WM_CLOSE => return LRESULT(0),
                WM_NCDESTROY => unsafe { detach(hwnd) },
                _ => {}
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::mpsc::channel;
    use windows::Win32::Foundation::ERROR_CLASS_DOES_NOT_EXIST;

    #[test]
    fn v_digit_rows_are_clickable_before_keyboard_selection_is_armed() {
        let panel = Panel::new(|_| {}).unwrap();
        let mut update = CompositionUpdate {
            preedit: "v2".into(),
            v_mode: true,
            candidates: vec!["①".into(), "②".into()],
            ..Default::default()
        };
        for expected in [KeyKind::Choose(2), KeyKind::Digit(2)] {
            let layout = arrange(panel.hwnd, &update, 96, 640).unwrap();
            assert_eq!(layout.labels[1].key, Some(expected));
            assert!(!unsafe { IsWindowVisible(panel.hwnd) }.as_bool());
            update.v_mode = false;
        }
    }

    #[test]
    fn panel_arrows_work_without_physical_page_keys_and_stop_at_edges() {
        let mut update = CompositionUpdate {
            page: 1,
            pages: 3,
            ..Default::default()
        };
        assert_eq!(
            page_keys(&update),
            (Some(KeyKind::PageUp), Some(KeyKind::PageDown))
        );
        update.page_pgup_pgdn = false;
        let up = Some(KeyKind::PanelPageUp);
        let down = Some(KeyKind::PanelPageDown);
        assert_eq!(page_keys(&update), (up, down));
        update.page = 0;
        assert_eq!(page_keys(&update), (None, down));
        update.page = 2;
        assert_eq!(page_keys(&update), (up, None));
        update.page = 0;
        update.pages = 1;
        assert_eq!(page_keys(&update), (None, None));
    }

    #[test]
    fn class_survives_a_pending_creation_and_unregisters_on_the_last_thread() {
        // No other test uses this class. The gap with no HWND distinguishes
        // our lease from Win32 simply refusing to unregister a live class.
        const NAME: PCWSTR = w!("Graver.Candidates.Test.Pending");
        static USERS: Mutex<usize> = Mutex::new(0);
        let first = ClassLease::acquire(NAME, &USERS).unwrap();
        let instance = first.instance;
        let first = Panel::create(first, |_| {}).unwrap();
        let (acquired, pending) = channel();
        let (destroyed, resume) = channel();
        let worker = std::thread::spawn(move || {
            let lease = ClassLease::acquire(NAME, &USERS).unwrap();
            acquired.send(()).unwrap();
            resume.recv().unwrap();
            let panel = Panel::create(lease, |_| {}).unwrap();
            assert!(!unsafe { IsWindowVisible(panel.hwnd) }.as_bool());
            assert_eq!(
                unsafe { SendMessageW(panel.hwnd, WM_MOUSEACTIVATE, None, None) },
                LRESULT(MA_NOACTIVATE as isize)
            );
        });
        pending.recv().unwrap();
        drop(first);
        destroyed.send(()).unwrap();
        worker.join().unwrap();

        let err =
            unsafe { GetClassInfoW(Some(instance), NAME, &mut WNDCLASSW::default()) }.unwrap_err();
        assert_eq!(err.code(), ERROR_CLASS_DOES_NOT_EXIST.to_hresult());
    }

    #[test]
    fn window_proc_isolates_a_panicking_callback_and_keeps_dispatching() {
        let calls = Rc::new(Cell::new(0));
        let seen = calls.clone();
        let panel = Panel::new(move |_| {
            seen.set(seen.get() + 1);
            if seen.get() == 1 {
                panic!("injected READY panic");
            }
        })
        .unwrap();
        for expected in 1..=2 {
            assert_eq!(
                unsafe { SendMessageW(panel.hwnd, READY, None, None) },
                LRESULT(0)
            );
            assert_eq!(calls.get(), expected);
        }
        assert!(!unsafe { IsWindowVisible(panel.hwnd) }.as_bool());
    }

    #[test]
    fn click_can_reenter_hide_and_destroy_the_panel() {
        let owner = Rc::new(Cell::new(None::<Panel>));
        let weak = Rc::downgrade(&owner);
        let panel = Panel::new(move |key| {
            if key == Some(KeyKind::Digit(1)) {
                let panel = weak.upgrade().unwrap().take().unwrap();
                panel.hide();
            }
        })
        .unwrap();
        let hwnd = panel.hwnd;
        let surface = panel.surface.clone();
        let update = CompositionUpdate {
            candidates: vec!["one".into()],
            ..Default::default()
        };
        *surface.layout.try_borrow_mut().unwrap() = arrange(hwnd, &update, 96, 500).unwrap();
        owner.set(Some(panel));
        let click =
            || unsafe { SendMessageW(hwnd, WM_LBUTTONUP, None, Some(LPARAM((35 << 16) | 10))) };
        let busy = surface.layout.try_borrow_mut().unwrap();
        click();
        assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());
        drop(busy);
        click();
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        assert!(surface.layout.try_borrow().unwrap().labels.is_empty());
    }

    #[test]
    fn print_client_draws_without_changing_the_callers_dc() {
        let panel = Panel::new(|_| {}).unwrap();
        let layout = arrange(panel.hwnd, &CompositionUpdate::default(), 96, 500).unwrap();
        *panel.surface.layout.try_borrow_mut().unwrap() = layout;
        unsafe {
            SetWindowPos(
                panel.hwnd,
                None,
                0,
                0,
                300,
                100,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE,
            )
            .unwrap();
            let bitmap = Owned::new(CreateBitmap(8, 8, 1, 1, None));
            assert!(!bitmap.is_invalid());
            let dc = CreateCompatibleDC(None);
            assert!(!dc.is_invalid());
            let _delete = OnDrop(|| {
                let _ = DeleteDC(dc);
            });
            assert!(!SelectObject(dc, (*bitmap).into()).is_invalid());
            let font = GetCurrentObject(dc, OBJ_FONT);
            let mode = GetBkMode(dc);
            let color = GetTextColor(dc);
            assert_eq!(SetPixel(dc, 0, 0, COLORREF(0)), COLORREF(0));
            assert_eq!(GetPixel(dc, 0, 0), COLORREF(0));
            SendMessageW(panel.hwnd, WM_PRINTCLIENT, Some(WPARAM(dc.0 as _)), None);
            assert_eq!(GetPixel(dc, 0, 0), PAPER);
            assert_eq!(GetCurrentObject(dc, OBJ_FONT), font);
            assert_eq!(GetBkMode(dc), mode);
            assert_eq!(GetTextColor(dc), color);
        }
    }

    #[test]
    fn right_bottom_corner_on_monitor_left_of_primary() {
        let area = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let caret = RECT {
            left: -10,
            top: 1000,
            right: -9,
            bottom: 1020,
        };
        let rect = place(caret, area, SIZE { cx: 300, cy: 64 }).unwrap();
        assert_eq!((rect.left, rect.right), (-300, 0));
        assert!(rect.bottom < caret.top);
    }

    #[test]
    fn placement_at_coordinate_limits_keeps_the_gap_and_size() {
        let area = RECT {
            left: i32::MIN,
            top: i32::MIN,
            right: i32::MAX,
            bottom: i32::MAX,
        };
        let caret = RECT {
            left: i32::MAX,
            right: i32::MAX,
            top: i32::MAX - 1,
            bottom: i32::MAX,
        };
        let rect = place(caret, area, SIZE { cx: 300, cy: 64 }).unwrap();
        assert_eq!((rect.left, rect.right), (i32::MAX - 300, i32::MAX));
        assert_eq!((rect.top, rect.bottom), (i32::MAX - 68, i32::MAX - 4));

        let caret = RECT {
            left: i32::MIN,
            right: i32::MIN,
            top: i32::MIN,
            ..caret
        };
        let rect = place(caret, area, SIZE { cx: 300, cy: 64 }).unwrap();
        assert_eq!((rect.left, rect.top), (i32::MIN, i32::MIN));
        assert_eq!((rect.right, rect.bottom), (i32::MIN + 300, i32::MIN + 64));
    }

    #[test]
    fn invalid_or_unusable_geometry_has_no_placement() {
        let caret = RECT {
            bottom: 15,
            ..Default::default()
        };
        let area = RECT {
            right: 800,
            bottom: 600,
            ..Default::default()
        };
        let size = SIZE { cx: 300, cy: 64 };
        assert_eq!(place(caret, area, size).unwrap().top, 18);
        for bad in [
            RECT { right: 0, ..area },
            RECT { bottom: 0, ..area },
            RECT {
                left: i32::MAX,
                right: i32::MIN,
                ..area
            },
            RECT {
                top: i32::MAX,
                bottom: i32::MIN,
                ..area
            },
        ] {
            assert!(place(caret, bad, size).is_none());
        }
        for n in [i32::MIN, -1, 0, i32::MAX] {
            assert!(place(caret, area, SIZE { cx: n, ..size }).is_none());
            assert!(place(caret, area, SIZE { cy: n, ..size }).is_none());
        }
        assert!(place(RECT { top: 16, ..caret }, area, size).is_none());
        assert!(place(RECT { right: -1, ..caret }, area, size).is_none());
    }
}
