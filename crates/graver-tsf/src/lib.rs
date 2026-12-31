// link.exe prints a status line when it writes the import library.
#![allow(linker_messages)]

//! In-process Text Services Framework front end.
//!
//! Windows loads this DLL into every application that uses Graver. Keep it
//! thin: no dictionary, no UI runtime, and no async runtime. The composition
//! engine stays in graver-service. Both architectures share the same CLSID.
//!
//! This crate does not define DllMain. Do not connect the pipe, create a thread,
//! or initialize COM from DllMain.

mod bridge;
mod client;
mod decision;
mod factory;
mod panel;
mod protocol;
mod registration;
mod scope;
mod service;

pub use client::{ClientError, IO_TIMEOUT_MS, Session};
pub use decision::{KeyDecision, KeyModifiers, PreviewKey, decide_key, preview_eaten};
pub use protocol::{
    CandidateActions, ClientRequest, ClientResponse, CompositionUpdate, KeyKind, KeyRequest,
    PIPE_NAME, PROTOCOL_VERSION, ProtocolError,
};

use core::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, E_INVALIDARG, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
        },
        UI::TextServices::ITfTextInputProcessor,
    },
    core::{GUID, HRESULT, Interface},
};

use factory::class_object;

#[cfg(not(panic = "unwind"))]
compile_error!("graver-tsf requires panic=unwind to isolate panics from the host");

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(payload) => {
            // Foreign callers cannot unwind. A custom panic payload may itself panic on drop.
            if let Err(secondary) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
            {
                std::mem::forget(secondary);
            }
            fallback
        }
    }
}

fn com<T>(f: impl FnOnce() -> windows_core::Result<T>) -> windows_core::Result<T> {
    guard(None, || Some(f())).unwrap_or_else(|| Err(E_UNEXPECTED.into()))
}

/// {91a1da98-cdfb-4d2e-8b83-4a2c18e65adf}
pub const TEXT_SERVICE_CLSID: GUID = GUID::from_u128(0x91a1da98_cdfb_4d2e_8b83_4a2c18e65adf);

/// {cc7adea0-2390-4dd0-8193-63fa8f04e057}
pub const PROFILE_GUID: GUID = GUID::from_u128(0xcc7adea0_2390_4dd0_8193_63fa8f04e057);

pub const DISPLAY_NAME: &str = "Graver";

/// Simplified Chinese.
pub const LANGID_ZH_CN: u16 = 0x0804;

static OBJECTS: AtomicUsize = AtomicUsize::new(0);
static LOCKS: AtomicUsize = AtomicUsize::new(0);

struct ModuleLease;

impl ModuleLease {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ModuleLease {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn text_input_processor_iid() -> GUID {
    ITfTextInputProcessor::IID
}

/// # Safety
///
/// `ppv` must be null or point to a caller-owned pointer slot. This is the
/// COM `DllGetClassObject` contract. On failure the slot is set to null.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        // SAFETY: a null slot cannot be written. COM callers pass a valid slot.
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe { *ppv = core::ptr::null_mut() };
        if rclsid.is_null() || unsafe { *rclsid } != TEXT_SERVICE_CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        if riid.is_null() {
            return E_INVALIDARG;
        }
        class_object(riid, ppv)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    guard(S_FALSE, || {
        if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    guard(E_UNEXPECTED, || registration::run(true).into())
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    guard(E_UNEXPECTED, || registration::run(false).into())
}

#[cfg(test)]
mod desktop_test;

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{System::Com::IClassFactory, UI::TextServices::ITfKeyEventSink};

    pub(super) static COM_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn identities_stay_distinct() {
        assert_ne!(TEXT_SERVICE_CLSID, GUID::from_u128(0));
        assert_ne!(PROFILE_GUID, TEXT_SERVICE_CLSID);
        assert_ne!(text_input_processor_iid(), GUID::from_u128(0));
        assert_eq!(DISPLAY_NAME, "Graver");
        assert_eq!(LANGID_ZH_CN, 0x0804);
    }

    #[test]
    fn invalid_class_and_non_dll_registration_are_rejected() {
        let mut slot = core::ptr::dangling_mut::<core::ffi::c_void>();
        assert_eq!(
            unsafe { DllGetClassObject(core::ptr::null(), core::ptr::null(), &mut slot) },
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(slot.is_null());
        // Unit tests run from an exe; neither entry point may edit the registry.
        assert_eq!(DllRegisterServer(), E_INVALIDARG);
        assert_eq!(DllUnregisterServer(), E_INVALIDARG);
    }
    #[test]
    fn class_factory_creates_the_text_service() {
        let _lock = COM_TEST.lock().unwrap();
        let mut slot = core::ptr::dangling_mut::<c_void>();
        let hr = unsafe { DllGetClassObject(&TEXT_SERVICE_CLSID, &IClassFactory::IID, &mut slot) };
        assert_eq!(hr, S_OK);
        assert!(!slot.is_null());
        let factory = unsafe { IClassFactory::from_raw(slot) };
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        unsafe { factory.LockServer(true).unwrap() };
        let service: ITfTextInputProcessor = unsafe { factory.CreateInstance(None) }.unwrap();
        unsafe { factory.LockServer(false).unwrap() };
        drop(factory);
        assert_eq!(DllCanUnloadNow(), S_FALSE);
        let _sink: ITfKeyEventSink = service.cast().unwrap();
    }

    #[test]
    fn native_thread_manager_can_activate_and_deactivate_local_profile() {
        let _lock = COM_TEST.lock().unwrap();
        with_local_profile(2, |_, activate| activate());
    }

    pub(super) fn with_local_profile(
        rounds: u32,
        check: impl Fn(&windows::Win32::UI::TextServices::ITfThreadMgr, &dyn Fn()),
    ) {
        use windows::Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoRegisterClassObject, CoRevokeClassObject, CoUninitialize, REGCLS_MULTIPLEUSE,
            },
            UI::TextServices::{
                CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, ITfInputProcessorProfileMgr,
                ITfInputProcessorProfiles, ITfKeystrokeMgr, ITfThreadMgr, TF_INPUTPROCESSORPROFILE,
                TF_IPP_FLAG_ACTIVE, TF_PROFILETYPE_INPUTPROCESSOR, TF_RP_LOCALTHREAD,
                TF_URP_LOCALTHREAD,
            },
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            {
                let thread: ITfThreadMgr =
                    CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
                let mut slot = core::ptr::null_mut();
                DllGetClassObject(&TEXT_SERVICE_CLSID, &IClassFactory::IID, &mut slot)
                    .ok()
                    .unwrap();
                let factory = IClassFactory::from_raw(slot);
                let cookie = CoRegisterClassObject(
                    &TEXT_SERVICE_CLSID,
                    &factory,
                    CLSCTX_INPROC_SERVER,
                    REGCLS_MULTIPLEUSE,
                )
                .unwrap();
                let profiles: ITfInputProcessorProfileMgr =
                    CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
                        .unwrap();
                // A different input language can defer activation until a language
                // switch. Exercise foreground activation immediately on this thread.
                let language = profiles
                    .cast::<ITfInputProcessorProfiles>()
                    .unwrap()
                    .GetCurrentLanguage()
                    .unwrap();
                profiles
                    .RegisterProfile(
                        &TEXT_SERVICE_CLSID,
                        language,
                        &PROFILE_GUID,
                        &DISPLAY_NAME.encode_utf16().collect::<Vec<_>>(),
                        &[],
                        0,
                        Default::default(),
                        0,
                        true,
                        TF_RP_LOCALTHREAD,
                    )
                    .unwrap();
                let activate = || {
                    let mut status = TF_INPUTPROCESSORPROFILE::default();
                    profiles
                        .GetProfile(
                            TF_PROFILETYPE_INPUTPROCESSOR,
                            language,
                            &TEXT_SERVICE_CLSID,
                            &PROFILE_GUID,
                            Default::default(),
                            &mut status,
                        )
                        .unwrap();
                    // A local profile can be active but lose foreground on first focus.
                    if status.dwFlags & TF_IPP_FLAG_ACTIVE != 0
                        && thread
                            .cast::<ITfKeystrokeMgr>()
                            .unwrap()
                            .GetForeground()
                            .ok()
                            != Some(TEXT_SERVICE_CLSID)
                    {
                        profiles
                            .DeactivateProfile(
                                TF_PROFILETYPE_INPUTPROCESSOR,
                                language,
                                &TEXT_SERVICE_CLSID,
                                &PROFILE_GUID,
                                Default::default(),
                                0,
                            )
                            .unwrap();
                    }
                    profiles
                        .ActivateProfile(
                            TF_PROFILETYPE_INPUTPROCESSOR,
                            language,
                            &TEXT_SERVICE_CLSID,
                            &PROFILE_GUID,
                            Default::default(),
                            0,
                        )
                        .unwrap();
                    assert_eq!(
                        thread
                            .cast::<ITfKeystrokeMgr>()
                            .unwrap()
                            .GetForeground()
                            .unwrap(),
                        TEXT_SERVICE_CLSID
                    );
                };
                for _ in 0..rounds {
                    thread.Activate().unwrap();
                    check(&thread, &activate);
                    thread.Deactivate().unwrap();
                }
                profiles
                    .UnregisterProfile(
                        &TEXT_SERVICE_CLSID,
                        language,
                        &PROFILE_GUID,
                        TF_URP_LOCALTHREAD,
                    )
                    .unwrap();
                CoRevokeClassObject(cookie).unwrap();
            }
            CoUninitialize();
        }
    }

    #[test]
    fn wrong_clsid_or_iid_fails_and_clears_the_slot() {
        let _lock = COM_TEST.lock().unwrap();
        let mut slot = core::ptr::dangling_mut::<c_void>();
        let hr = unsafe { DllGetClassObject(&PROFILE_GUID, &IClassFactory::IID, &mut slot) };
        assert_eq!(hr, CLASS_E_CLASSNOTAVAILABLE);
        assert!(slot.is_null());

        slot = core::ptr::dangling_mut::<c_void>();
        let hr = unsafe { DllGetClassObject(&TEXT_SERVICE_CLSID, &PROFILE_GUID, &mut slot) };
        assert_eq!(hr, windows::Win32::Foundation::E_NOINTERFACE);
        assert!(slot.is_null());

        slot = core::ptr::dangling_mut::<c_void>();
        let factory_slot = {
            let hr =
                unsafe { DllGetClassObject(&TEXT_SERVICE_CLSID, &IClassFactory::IID, &mut slot) };
            assert_eq!(hr, S_OK);
            slot
        };
        let factory = unsafe { IClassFactory::from_raw(factory_slot) };
        let mut created = core::ptr::dangling_mut::<c_void>();
        let hr = unsafe {
            (Interface::vtable(&factory).CreateInstance)(
                Interface::as_raw(&factory),
                core::ptr::null_mut(),
                &PROFILE_GUID,
                &mut created,
            )
        };
        assert!(hr.is_err());
        assert!(created.is_null());
    }
}
