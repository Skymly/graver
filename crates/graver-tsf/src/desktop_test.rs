//! Opt-in Windows integration check. Uses a real TSF profile, RichEdit text
//! store and IPC, not physical input or a substitute for installed-host QA.
use std::{
    cell::RefCell,
    process::{Child, Command},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            LibraryLoader::LoadLibraryW,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyboardState, MAPVK_VK_TO_VSC, MapVirtualKeyW, SetFocus,
                SetKeyboardState, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT,
            },
            TextServices::{
                CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, GUID_TFCAT_TIP_KEYBOARD,
                ITfContext, ITfInputProcessorProfileMgr, ITfKeyEventSink, ITfKeystrokeMgr,
                ITfMessagePump, ITfThreadMgr, TF_INPUTPROCESSORPROFILE, TF_IPP_FLAG_ENABLED,
                TF_PROFILETYPE_INPUTPROCESSOR,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Interface, w},
};

thread_local! {
    pub(super) static SINK: RefCell<Option<ITfKeyEventSink>> = const { RefCell::new(None) };
}

fn pump(ms: u64) {
    let start = Instant::now();
    let mut msg = MSG::default();
    while start.elapsed() < Duration::from_millis(ms) {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn content(edit: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(edit, &mut buf) };
    String::from_utf16(&buf[..n as usize]).unwrap()
}

fn popup() -> HWND {
    let mut previous = None;
    unsafe {
        loop {
            let hwnd = FindWindowExW(None, previous, super::panel::CLASS, w!("Graver")).unwrap();
            if GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId() {
                return hwnd;
            }
            previous = Some(hwnd);
        }
    }
}

fn inspect(panel: HWND) {
    println!("PID={} HWND={}", std::process::id(), panel.0 as usize);
    pump(4000);
}

fn shift_release(sink: &ITfKeyEventSink, context: &ITfContext, chord: bool) -> bool {
    let shift = WPARAM(VK_SHIFT.0.into());
    let down = LPARAM(1);
    let up = LPARAM(0xc0000001u32 as isize);
    unsafe {
        let mut state = [0; 256];
        GetKeyboardState(&mut state).unwrap();
        let mut held = state;
        held[VK_SHIFT.0 as usize] = 0x80;
        SetKeyboardState(&held).unwrap();
        assert!(!sink.OnTestKeyDown(context, shift, down).unwrap().as_bool());
        if chord {
            assert!(
                !sink
                    .OnTestKeyDown(context, WPARAM(b'A'.into()), down)
                    .unwrap()
                    .as_bool()
            );
        }
        SetKeyboardState(&state).unwrap();
        let preview = sink.OnTestKeyUp(context, shift, up).unwrap().as_bool();
        assert_eq!(sink.OnKeyUp(context, shift, up).unwrap().as_bool(), preview);
        preview
    }
}

fn check_modifiers(sink: &ITfKeyEventSink, context: &ITfContext) {
    // SetKeyboardState is local to this test thread; no desktop input is injected.
    struct Restore([u8; 256]);
    impl Drop for Restore {
        fn drop(&mut self) {
            unsafe { SetKeyboardState(&self.0).unwrap() };
        }
    }
    unsafe {
        let mut original = Restore([0; 256]);
        GetKeyboardState(&mut original.0).unwrap();
        let preview = |vk: u8| {
            sink.OnTestKeyDown(context, WPARAM(vk.into()), LPARAM(1))
                .unwrap()
                .as_bool()
        };
        for digit in b'0'..=b'9' {
            assert!(!preview(digit));
        }
        for (modifier, state) in [(VK_CONTROL, 0x80), (VK_MENU, 0x80), (VK_CAPITAL, 1)] {
            let mut keys = original.0;
            keys[modifier.0 as usize] = state;
            SetKeyboardState(&keys).unwrap();
            assert!(!preview(b'C'));
            assert!(
                !sink
                    .OnKeyDown(context, WPARAM(b'C'.into()), LPARAM(1))
                    .unwrap()
                    .as_bool()
            );
        }
        SetKeyboardState(&original.0).unwrap();
        assert!(!shift_release(sink, context, true));
        assert!(preview(b'N'));
        assert!(shift_release(sink, context, false));
        assert!(!preview(b'N'));
        assert!(shift_release(sink, context, false));
        assert!(preview(b'N'));
    }
}

fn with_editor(
    thread: &ITfThreadMgr,
    activate: &dyn Fn(),
    check: impl FnOnce(HWND, HWND, ITfContext),
) {
    unsafe {
        let library = LoadLibraryW(w!("Msftedit.dll")).unwrap();
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Graver TSF integration"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            600,
            180,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("RICHEDIT50W"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            10,
            10,
            540,
            90,
            Some(window),
            None,
            None,
            None,
        )
        .unwrap();
        let _ = SetFocus(Some(edit));
        pump(300);
        assert_eq!(GetFocus(), edit);
        // Windows restores its input profile on initial focus. Select Graver
        // after that transition, as the user would in the editor.
        activate();
        pump(150);
        assert_eq!(
            thread
                .cast::<ITfKeystrokeMgr>()
                .unwrap()
                .GetForeground()
                .unwrap(),
            crate::TEXT_SERVICE_CLSID
        );
        let context = thread.GetFocus().unwrap().GetTop().unwrap();
        assert_eq!(context.GetActiveView().unwrap().GetWnd().unwrap(), edit);
        check(window, edit, context);
        DestroyWindow(window).unwrap();
        windows::Win32::Foundation::FreeLibrary(library).unwrap();
    }
}

fn check_input(thread: &ITfThreadMgr, activate: &dyn Fn(), system_routing: bool) {
    let keys: ITfKeystrokeMgr = thread.cast().unwrap();
    let messages: ITfMessagePump = thread.cast().unwrap();
    with_editor(thread, activate, |window, edit, context| unsafe {
        let sink = (!system_routing).then(|| SINK.with(|slot| slot.borrow().clone()).unwrap());
        let send = |vk: u8| {
            let w = WPARAM(vk.into());
            let l = LPARAM(1 | ((MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) as isize) << 16));
            if system_routing {
                PostMessageW(Some(edit), WM_KEYDOWN, w, l).unwrap();
                let mut msg = MSG::default();
                let mut found = false.into();
                messages
                    .PeekMessageW(
                        &mut msg,
                        edit,
                        WM_KEYDOWN,
                        WM_KEYDOWN,
                        PM_REMOVE.0,
                        &mut found,
                    )
                    .unwrap();
                assert!(found.as_bool());
                if !keys.TestKeyDown(msg.wParam, msg.lParam).unwrap().as_bool() {
                    let profiles: ITfInputProcessorProfileMgr = CoCreateInstance(
                        &CLSID_TF_InputProcessorProfiles,
                        None,
                        CLSCTX_INPROC_SERVER,
                    )
                    .unwrap();
                    let mut active = TF_INPUTPROCESSORPROFILE::default();
                    profiles
                        .GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut active)
                        .unwrap();
                    panic!(
                        "TSF preview {vk}: keyboard={:?}, foreground={:?}",
                        active.clsid,
                        keys.GetForeground().unwrap()
                    );
                }
                assert!(
                    keys.KeyDown(msg.wParam, msg.lParam).unwrap().as_bool(),
                    "TSF accept {vk}"
                );
            } else {
                let sink = sink.as_ref().unwrap();
                assert!(
                    sink.OnTestKeyDown(&context, w, l).unwrap().as_bool(),
                    "sink preview {vk}"
                );
                assert!(
                    sink.OnKeyDown(&context, w, l).unwrap().as_bool(),
                    "sink accept {vk}"
                );
            }
        };
        let press = |vk: u8| {
            send(vk);
            pump(75);
            assert_eq!(GetFocus(), edit);
        };
        for (i, ch) in b"NIHAO".iter().enumerate() {
            press(*ch);
            assert_eq!(content(edit), &"nihao"[..=i]);
        }
        let panel = popup();
        assert!(IsWindowVisible(panel).as_bool());
        let capture = std::env::var("GRAVER_INSPECT_PANEL").unwrap_or_default();
        if capture == "horizontal" {
            inspect(panel);
        }
        press(b' ');
        assert!(!IsWindowVisible(panel).as_bool());
        assert_eq!(content(edit), "你好");
        for ch in b"ZHONGGUO1" {
            press(*ch);
        }
        assert_eq!(content(edit), "你好中国");
        press(b'S');
        press(0x1b);
        assert_eq!(content(edit), "你好中国");
        for ch in b"SHI" {
            press(*ch);
        }
        press(0x22);
        press(0x21);
        assert!(IsWindowVisible(panel).as_bool());
        let mut area = RECT::default();
        GetClientRect(panel, &mut area).unwrap();
        let vertical = capture == "vertical-nine";
        if vertical {
            assert!(area.bottom > area.right);
            inspect(panel);
        }
        let click = |x, y| {
            let point = LPARAM(((y << 16) | x) as isize);
            SendMessageW(panel, WM_LBUTTONUP, None, Some(point));
            pump(100);
            assert_eq!(GetFocus(), edit);
        };
        let row = area.bottom / if vertical { 10 } else { 2 };
        click(area.right - row / 2, row / 2);
        click(area.right - row * 5 / 4, row / 2);
        click(area.right / 10, area.bottom - row / 2);
        let first = if vertical {
            "你好中国十"
        } else {
            "你好中国是"
        };
        assert_eq!(content(edit), first);
        assert!(!IsWindowVisible(panel).as_bool());
        for vk in b"NIHAO ZHONGGUO1" {
            send(*vk);
        }
        pump(450);
        assert_eq!(content(edit), format!("{first}你好中国"));
        if let Some(sink) = &sink {
            assert!(
                !sink
                    .OnTestKeyDown(&context, WPARAM(b'0'.into()), LPARAM(1))
                    .unwrap()
                    .as_bool()
            );
            press(b'N');
            press(b'I');
            press(b'0');
            press(b'1');
            for vk in b"TANHUAN" {
                press(*vk);
            }
            press(0xdd);
            assert_eq!(content(edit), format!("{first}你好中国你痪"));
            let back = WPARAM(8);
            let repeated = LPARAM(1 | (1 << 30));
            press(b'N');
            press(8);
            assert!(
                sink.OnTestKeyDown(&context, back, repeated)
                    .unwrap()
                    .as_bool()
            );
            assert!(sink.OnKeyDown(&context, back, repeated).unwrap().as_bool());
            pump(510);
            assert!(
                !sink
                    .OnTestKeyDown(&context, back, repeated)
                    .unwrap()
                    .as_bool()
            );
            press(b'N');
            press(8);
            assert!(
                !sink
                    .OnTestKeyDown(&context, back, LPARAM(1))
                    .unwrap()
                    .as_bool()
            );
            // Do not pump the Enter reply between the language switch and X.
            press(b'N');
            assert!(shift_release(sink, &context, false));
            send(b'X');
            pump(300);
            assert_eq!(content(edit), format!("{first}你好中国你痪nx"));
            assert!(!IsWindowVisible(panel).as_bool());
            assert!(shift_release(sink, &context, false));
            let password = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("RICHEDIT50W"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_PASSWORD as u32),
                10,
                104,
                540,
                30,
                Some(window),
                None,
                None,
                None,
            )
            .unwrap();
            press(b'N');
            assert!(IsWindowVisible(panel).as_bool());
            send(b'I');
            let _ = SetFocus(Some(password));
            pump(150);
            assert_eq!(GetFocus(), password);
            assert!(!IsWindowVisible(panel).as_bool());
            let private = thread.GetFocus().unwrap().GetTop().unwrap();
            assert_eq!(private.GetActiveView().unwrap().GetWnd().unwrap(), password);
            let n = WPARAM(b'N'.into());
            assert!(
                !sink
                    .OnTestKeyDown(&private, n, LPARAM(1))
                    .unwrap()
                    .as_bool()
            );
            assert!(!sink.OnKeyDown(&private, n, LPARAM(1)).unwrap().as_bool());
            assert!(
                !shift_release(sink, &private, false),
                "password field switched language"
            );
            pump(100);
            assert!(content(password).is_empty());
            assert_eq!(content(edit), format!("{first}你好中国你痪nx"));
        }
    });
}

struct TestService(Child);

impl TestService {
    fn start() -> Self {
        assert!(
            crate::Session::connect(crate::PIPE_NAME).is_err(),
            "default pipe already in use"
        );
        let exe = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/release/graver-service.exe"
        );
        let mut child = Self(
            Command::new(exe)
                .env_remove("LOCALAPPDATA")
                .spawn()
                .unwrap(),
        );
        let start = Instant::now();
        while crate::Session::connect(crate::PIPE_NAME).is_err() {
            assert!(
                child.0.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        child
    }
}

impl Drop for TestService {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires interactive Windows desktop, unused default pipe and release graver-service"]
fn rich_edit_service_restart() {
    super::tests::with_local_profile(1, |thread, activate| {
        let service = TestService::start();
        with_editor(thread, activate, |_, edit, context| unsafe {
            let sink = SINK.with(|slot| slot.borrow().clone()).unwrap();
            let preview = |vk: u8| {
                sink.OnTestKeyDown(&context, WPARAM(vk.into()), LPARAM(1))
                    .unwrap()
                    .as_bool()
            };
            let send = |vk: u8| {
                sink.OnKeyDown(&context, WPARAM(vk.into()), LPARAM(1))
                    .unwrap()
                    .as_bool()
            };
            check_modifiers(&sink, &context);
            assert!(preview(b'N') && send(b'N'));
            pump(100);
            assert_eq!(content(edit), "n");
            let panel = popup();
            assert!(IsWindowVisible(panel).as_bool());
            drop(service);
            assert!(!preview(b'I'), "offline key captured at preview");
            assert!(!send(b'I'), "offline key captured at dispatch");
            pump(100);
            assert!(
                !shift_release(&sink, &context, false),
                "offline Shift switched language"
            );
            assert!(!IsWindowVisible(panel).as_bool());
            assert_eq!(
                content(edit),
                "n",
                "lost preedit or replayed a returned key"
            );

            let _restarted = TestService::start();
            let start = Instant::now();
            while !preview(b'N') {
                assert!(
                    start.elapsed() < Duration::from_secs(3),
                    "did not reconnect"
                );
                pump(30);
            }
            for vk in b"NIHAO " {
                assert!(send(*vk));
            }
            pump(350);
            assert_eq!(content(edit), "n你好");
        });
    });
}

#[test]
#[ignore = "requires interactive Windows desktop and running graver-service with default settings"]
fn native_rich_edit_composition() {
    super::tests::with_local_profile(1, |thread, activate| check_input(thread, activate, true));
}

#[test]
#[ignore = "requires interactive Windows desktop and running graver-service with default settings"]
fn rich_edit_from_com_sink() {
    super::tests::with_local_profile(1, |thread, activate| check_input(thread, activate, false));
}

#[test]
#[ignore = "requires installed and enabled Graver keyboard, active zh-CN language and default service"]
fn installed_rich_edit_composition() {
    // No local class factory, profile registration, or direct key sink here.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        {
            let thread: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let profiles: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
                    .unwrap();
            thread.Activate().unwrap();
            let mut profile = TF_INPUTPROCESSORPROFILE::default();
            profiles
                .GetProfile(
                    TF_PROFILETYPE_INPUTPROCESSOR,
                    crate::LANGID_ZH_CN,
                    &crate::TEXT_SERVICE_CLSID,
                    &crate::PROFILE_GUID,
                    Default::default(),
                    &mut profile,
                )
                .unwrap();
            assert_eq!(profile.catid, GUID_TFCAT_TIP_KEYBOARD);
            assert_ne!(profile.dwFlags & TF_IPP_FLAG_ENABLED, 0);
            check_input(
                &thread,
                &|| {
                    profiles
                        .ActivateProfile(
                            TF_PROFILETYPE_INPUTPROCESSOR,
                            crate::LANGID_ZH_CN,
                            &crate::TEXT_SERVICE_CLSID,
                            &crate::PROFILE_GUID,
                            Default::default(),
                            0,
                        )
                        .unwrap();
                    let mut active = TF_INPUTPROCESSORPROFILE::default();
                    profiles
                        .GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut active)
                        .unwrap();
                    assert_eq!(active.clsid, crate::TEXT_SERVICE_CLSID);
                    assert_eq!(active.guidProfile, crate::PROFILE_GUID);
                },
                true,
            );
            thread.Deactivate().unwrap();
        }
        CoUninitialize();
    }
}
