//! A small, apartment-local Win32 popup. No secondary UI loop or focus transfer.
use crate::{CompositionUpdate, KeyKind, registration::module};
use std::cell::RefCell;
use std::rc::Rc;
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM},
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, Result, w},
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
    font: HFONT,
}

impl Drop for Layout {
    fn drop(&mut self) {
        if !self.font.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

struct Surface {
    layout: RefCell<Layout>,
    callback: Box<dyn Fn(Option<KeyKind>)>,
}

pub(super) struct Panel {
    pub hwnd: HWND,
    surface: Rc<Surface>,
    instance: HINSTANCE,
}

fn place(anchor: RECT, area: RECT, size: SIZE) -> RECT {
    let width = size.cx.min(area.right - area.left);
    let height = size.cy.min(area.bottom - area.top);
    let left = anchor.left.clamp(area.left, area.right - width);
    let top = if anchor.bottom + height + 3 <= area.bottom {
        anchor.bottom + 3
    } else {
        anchor.top - height - 3
    }
    .clamp(area.top, area.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

impl Panel {
    pub fn new(callback: impl Fn(Option<KeyKind>) + 'static) -> Result<Self> {
        let instance = HINSTANCE(module()?.0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            ..Default::default()
        };
        let surface = Rc::new(Surface {
            layout: RefCell::new(Layout::default()),
            callback: Box::new(callback),
        });
        unsafe {
            // Multiple active apartments in one host may share this local class.
            if RegisterClassW(&class) == 0
                && windows::Win32::Foundation::GetLastError()
                    != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
            {
                return Err(windows::core::Error::from_thread());
            }
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                w!("Graver"),
                WS_POPUP | WS_BORDER,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&surface) as _);
            Ok(Self {
                hwnd,
                surface,
                instance,
            })
        }
    }

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        *self.surface.layout.borrow_mut() = Layout::default();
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
            let dc = GetDC(Some(self.hwnd));
            if dc.is_invalid() {
                return self.hide();
            }
            let layout = arrange(
                dc,
                update,
                dpi as i32,
                info.rcWork.right - info.rcWork.left - 4,
            );
            ReleaseDC(Some(self.hwnd), dc);
            let rect = place(
                anchor,
                info.rcWork,
                SIZE {
                    cx: layout.size.cx + 2,
                    cy: layout.size.cy + 2,
                },
            );
            *self.surface.layout.borrow_mut() = layout;
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = UpdateWindow(self.hwnd);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            // Fails harmlessly until the last apartment closes its window.
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

fn arrange(dc: HDC, update: &CompositionUpdate, dpi: i32, max_width: i32) -> Layout {
    let px = |n: i32| (n * dpi.clamp(72, 480) + 48) / 96;
    let font = unsafe {
        CreateFontW(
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
        )
    };
    let old = unsafe { SelectObject(dc, font.into()) };
    let measure = |text: &[u16]| {
        let mut size = SIZE::default();
        unsafe {
            let _ = GetTextExtentPoint32W(dc, text, &mut size);
        }
        size.cx + px(18)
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
    let mut width = (measure(&code) + px(122)).max(px(214)).min(max_width);
    for (index, word) in update.candidates.iter().enumerate() {
        let text: Vec<_> = format!("{}. {word}", index + 1).encode_utf16().collect();
        let span = measure(&text).min(max_width - px(8));
        if (update.vertical && index > 0) || x + span + px(4) > max_width {
            top += row;
            x = px(4);
        }
        let rect = RECT {
            left: x,
            top,
            right: x + span,
            bottom: top + row,
        };
        labels.push(Label {
            rect,
            text,
            selected: index == update.selected,
            key: Some(KeyKind::Digit(index as u8 + 1)),
        });
        x += span;
        width = width.max(x + px(4));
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
    if update.pages > 0 {
        header(
            width - px(110),
            width - px(50),
            format!("{}/{}", update.page + 1, update.pages)
                .encode_utf16()
                .collect(),
            None,
        );
    }
    if update.page > 0 {
        header(
            width - px(50),
            width - px(26),
            vec![0x2039],
            Some(KeyKind::PageUp),
        );
    }
    if update.page + 1 < update.pages {
        header(
            width - px(26),
            width - px(2),
            vec![0x203a],
            Some(KeyKind::PageDown),
        );
    }
    unsafe {
        SelectObject(dc, old);
    }
    Layout {
        labels,
        font,
        size: SIZE {
            cx: width,
            cy: top + row + px(4),
        },
    }
}

fn draw(dc: HDC, area: RECT, layout: &mut Layout) {
    unsafe {
        let old = SelectObject(dc, layout.font.into());
        let paper = CreateSolidBrush(PAPER);
        let accent = CreateSolidBrush(ACTIVE);
        FillRect(dc, &area, paper);
        SetBkMode(dc, TRANSPARENT);
        for label in &mut layout.labels {
            if label.selected {
                FillRect(dc, &label.rect, accent);
            }
            SetTextColor(dc, if label.selected { PAPER } else { INK });
            let mut rect = label.rect;
            let align = if label.rect.top == 0 && label.rect.left < layout.size.cx / 3 {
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
        SelectObject(dc, old);
        let _ = DeleteObject(paper.into());
        let _ = DeleteObject(accent.into());
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Surface;
    if !ptr.is_null() {
        // The owner clears GWLP_USERDATA before dropping its Rc. Hold another
        // reference across reentrant TSF callbacks that may deactivate us.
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
                    draw(dc, ps.rcPaint, &mut surface.layout.borrow_mut());
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
            WM_PRINTCLIENT => {
                let mut area = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut area) }.is_ok() {
                    draw(HDC(w.0 as _), area, &mut surface.layout.borrow_mut());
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
                let key = surface
                    .layout
                    .borrow()
                    .labels
                    .iter()
                    .find(|label| {
                        let r = label.rect;
                        (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
                    })
                    .and_then(|label| label.key);
                if key.is_some() {
                    (surface.callback)(key);
                }
                return LRESULT(0);
            }
            WM_CLOSE => return LRESULT(0),
            WM_NCDESTROY => unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            },
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let rect = place(caret, area, SIZE { cx: 300, cy: 64 });
        assert_eq!((rect.left, rect.right), (-300, 0));
        assert!(rect.bottom < caret.top);
    }
}
