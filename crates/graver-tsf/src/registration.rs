use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, E_FAIL, E_INVALIDARG, ERROR_ALREADY_EXISTS, HMODULE},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                GetModuleHandleExW,
            },
            Registry::*,
        },
        UI::TextServices::{
            CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_TIP_KEYBOARD,
            ITfCategoryMgr, ITfInputProcessorProfileMgr,
        },
    },
    core::{PCWSTR, Result, w},
};

use crate::{DISPLAY_NAME, LANGID_ZH_CN, PROFILE_GUID, TEXT_SERVICE_CLSID};

pub(super) fn module() -> Result<HMODULE> {
    let mut handle = HMODULE::default();
    // FROM_ADDRESS interprets the string parameter as an address in this image.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(crate::DllGetClassObject as *const () as *const u16),
            &mut handle,
        )?;
    }
    Ok(handle)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) fn run(install: bool) -> Result<()> {
    let mut path = vec![0; 32768];
    let n = unsafe { GetModuleFileNameW(Some(module()?), &mut path) } as usize;
    if n == 0 || n >= path.len() {
        return Err(E_FAIL.into());
    }
    path.truncate(n);
    if !String::from_utf16_lossy(&path)
        .to_ascii_lowercase()
        .ends_with(".dll")
    {
        return Err(E_INVALIDARG.into());
    }
    // regsvr32 may already have initialized a different apartment.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr != windows::Win32::Foundation::RPC_E_CHANGED_MODE {
        hr.ok()?;
    }
    let result = change_registration(install, &path);
    if hr.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

fn change_registration(install: bool, path: &[u16]) -> Result<()> {
    let clsid = &TEXT_SERVICE_CLSID;
    let root = format!(r"Software\Classes\CLSID\{{{clsid:?}}}");
    let server = wide(&format!(r"{root}\InprocServer32"));
    let root = wide(&root);
    let server = PCWSTR(server.as_ptr());
    let root = PCWSTR(root.as_ptr());
    let profiles: ITfInputProcessorProfileMgr =
        unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)? };
    let categories: ITfCategoryMgr =
        unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)? };
    let category = &GUID_TFCAT_TIP_KEYBOARD;
    let machine = HKEY_LOCAL_MACHINE;
    let remove_keys = || unsafe {
        RegDeleteKeyW(machine, server).ok()?;
        RegDeleteKeyW(machine, root).ok()
    };
    if !install {
        let mut stored = vec![0u16; 32768];
        let mut size = (stored.len() * 2) as u32;
        unsafe {
            RegGetValueW(
                machine,
                server,
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(stored.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()?;
            if stored.get(..(size as usize / 2).saturating_sub(1)) != Some(path) {
                return Err(E_ACCESSDENIED.into());
            }
            profiles.UnregisterProfile(clsid, LANGID_ZH_CN, &PROFILE_GUID, 0)?;
            categories.UnregisterCategory(clsid, category, clsid)?;
        }
        return remove_keys();
    }
    // Never replace another installation. Only roll back keys we just created.
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    unsafe {
        RegCreateKeyExW(
            machine,
            root,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            Some(&mut disposition),
        )
        .ok()?;
        RegCloseKey(key).ok()?;
    }
    if disposition != REG_CREATED_NEW_KEY {
        return Err(ERROR_ALREADY_EXISTS.into());
    }
    let write = |name: PCWSTR, text: &[u16]| unsafe {
        RegSetKeyValueW(
            machine,
            server,
            name,
            REG_SZ.0,
            Some(text.as_ptr().cast()),
            std::mem::size_of_val(text) as u32,
        )
        .ok()
    };
    let result = (|| unsafe {
        let mut terminated = path.to_vec();
        terminated.push(0);
        write(PCWSTR::null(), &terminated)?;
        write(w!("ThreadingModel"), &wide("Apartment"))?;
        profiles.RegisterProfile(
            clsid,
            LANGID_ZH_CN,
            &PROFILE_GUID,
            &DISPLAY_NAME.encode_utf16().collect::<Vec<_>>(),
            path,
            0,
            Default::default(),
            0,
            true,
            0,
        )?;
        if let Err(err) = categories.RegisterCategory(clsid, category, clsid) {
            let _ = profiles.UnregisterProfile(clsid, LANGID_ZH_CN, &PROFILE_GUID, 0);
            return Err(err);
        }
        Ok(())
    })();
    if result.is_err() {
        unsafe {
            let _ = RegDeleteKeyW(machine, server);
            let _ = RegDeleteKeyW(machine, root);
        }
    }
    result
}
