use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf, Prefix},
};

use windows::{
    Win32::{
        Foundation::{
            E_ACCESSDENIED, E_FAIL, E_INVALIDARG, ERROR_ALREADY_EXISTS, ERROR_BUSY,
            ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, HMODULE,
        },
        Globalization::{CSTR_EQUAL, CompareStringOrdinal},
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
            Threading::CreateMutexW,
        },
        UI::TextServices::{
            CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_TIP_KEYBOARD,
            ITfCategoryMgr, ITfInputProcessorProfileMgr, TF_INPUTPROCESSORPROFILE,
            TF_PROFILETYPE_INPUTPROCESSOR,
        },
    },
    core::{Error, GUID, Owned, PCWSTR, Result, w},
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

// Lexical only: never resolve a registry-supplied path against the current
// directory, open a network share, or follow a junction to another install.
fn normalized_dll(raw: &[u16]) -> Result<PathBuf> {
    let text = String::from_utf16(raw).map_err(|_| E_INVALIDARG)?;
    if text.contains('\0') || !text.to_ascii_lowercase().ends_with(".dll") {
        return Err(E_INVALIDARG.into());
    }
    let mut parts = Path::new(&text).components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(E_INVALIDARG.into());
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(E_INVALIDARG.into());
    }
    let valid_name = |name: &OsStr| {
        name.to_str().is_some_and(|s| {
            !s.is_empty()
                && !s.contains([':', '/', '?', '*', '"', '<', '>', '|'])
                && !s.ends_with([' ', '.'])
        })
    };
    let mut path = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            PathBuf::from(format!(r"{}:\", drive as char))
        }
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share)
            if valid_name(host) && valid_name(share) =>
        {
            let mut unc = PathBuf::from(r"\\");
            unc.push(host);
            unc.push(share);
            unc
        }
        _ => return Err(E_INVALIDARG.into()),
    };
    for part in parts {
        match part {
            Component::Normal(name) if valid_name(name) => path.push(name),
            Component::ParentDir if !prefix.kind().is_verbatim() && path.pop() => (),
            _ => return Err(E_INVALIDARG.into()),
        }
    }
    if path.file_name().is_none() {
        return Err(E_INVALIDARG.into());
    }
    Ok(path)
}

fn verify_server(stored: &[u16], path: &[u16]) -> Result<()> {
    let normalized =
        |s| -> Result<Vec<u16>> { Ok(normalized_dll(s)?.as_os_str().encode_wide().collect()) };
    let stored = normalized(stored)?;
    let path = normalized(path)?;
    let comparison = unsafe { CompareStringOrdinal(&stored, &path, true) };
    if comparison.0 == 0 {
        return Err(Error::from_thread());
    }
    if comparison != CSTR_EQUAL {
        return Err(E_ACCESSDENIED.into());
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Scope {
    ComOnly,
    ComAndTsf,
}

fn registration_scope(
    install: bool,
    path: &[u16],
    current: Option<&[u16]>,
    peer: Option<&[u16]>,
    [arch, other]: [&str; 2],
) -> Result<Scope> {
    if install {
        if current.is_some() {
            return Err(ERROR_ALREADY_EXISTS.into());
        }
    } else {
        verify_server(current.ok_or(ERROR_FILE_NOT_FOUND)?, path)?;
    }
    // COM is redirected, but CTF\TIP is shared. Only the first install and
    // last uninstall own TSF. Never adopt a different installation as a peer.
    let Some(peer) = peer else {
        return Ok(Scope::ComAndTsf);
    };
    let dll = normalized_dll(path)?;
    let folder = dll.parent().ok_or(E_ACCESSDENIED)?;
    if !folder
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case(arch))
    {
        return Err(E_ACCESSDENIED.into());
    }
    let expected = folder
        .with_file_name(other)
        .join(dll.file_name().ok_or(E_ACCESSDENIED)?);
    verify_server(
        peer,
        &expected.as_os_str().encode_wide().collect::<Vec<_>>(),
    )?;
    Ok(Scope::ComOnly)
}

fn server_value(mut data: Vec<u16>, kind: REG_VALUE_TYPE, bytes: u32) -> Result<Vec<u16>> {
    let units = bytes as usize / 2;
    if kind != REG_SZ || !bytes.is_multiple_of(2) || units > data.len() {
        return Err(E_INVALIDARG.into());
    }
    data.truncate(units);
    if data.pop() != Some(0) || data.is_empty() || data.contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    Ok(data)
}

fn read_server(root: PCWSTR, view: REG_SAM_FLAGS) -> Result<Option<Vec<u16>>> {
    let mut key = HKEY::default();
    match unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, root, None, KEY_READ | view, &mut key) } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
        status => status.ok()?,
    }
    // An existing CLSID without a readable REG_SZ server is not an empty view.
    let key = unsafe { Owned::new(key) };
    let mut server = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            *key,
            w!("InprocServer32"),
            None,
            KEY_QUERY_VALUE | view,
            &mut server,
        )
        .ok()?;
    }
    let server = unsafe { Owned::new(server) };
    let mut stored = vec![0u16; 32768];
    let mut size = (stored.len() * 2) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    unsafe {
        RegQueryValueExW(
            *server,
            PCWSTR::null(),
            None,
            Some(&mut kind),
            Some(stored.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()?;
    }
    server_value(stored, kind, size).map(Some)
}

fn peer_server(root: PCWSTR) -> Result<Option<Vec<u16>>> {
    use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process};
    if cfg!(target_pointer_width = "64") {
        return read_server(root, KEY_WOW64_32KEY);
    }
    // Native 32-bit Windows ignores WOW64 flags and would return our own key.
    let mut wow64 = windows::core::BOOL::default();
    unsafe { IsWow64Process(GetCurrentProcess(), &mut wow64)? };
    if wow64.as_bool() {
        read_server(root, KEY_WOW64_64KEY)
    } else {
        Ok(None)
    }
}

pub(super) fn run(install: bool) -> Result<()> {
    let mut path = vec![0; 32768];
    let n = unsafe { GetModuleFileNameW(Some(module()?), &mut path) } as usize;
    if n == 0 || n >= path.len() {
        return Err(E_FAIL.into());
    }
    path.truncate(n);
    normalized_dll(&path)?;
    // The lifetime of the named object gates both bitnesses without waiting
    // (including on a reentrant call from COM).
    let _gate = unsafe {
        Owned::new(CreateMutexW(
            None,
            false,
            w!(r"Global\Graver.DevIme.Registration"),
        )?)
    };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(ERROR_BUSY.into());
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

fn rollback_error(error: Error, rollback: Result<()>) -> Error {
    match rollback {
        Ok(()) => error,
        Err(cleanup) => Error::new(error.code(), format!("{error}; rollback failed: {cleanup}")),
    }
}

fn change_tsf(install: bool, path: &[u16]) -> Result<()> {
    let clsid = &TEXT_SERVICE_CLSID;
    let profiles: ITfInputProcessorProfileMgr =
        unsafe { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)? };
    let categories: ITfCategoryMgr =
        unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)? };
    // Keyboard is a TIP type. Do not advertise tray, immersive or secure mode
    // support as a workaround for foreground key routing.
    let category = &GUID_TFCAT_TIP_KEYBOARD;
    // UnregisterProfile/Category do not document a distinct "already absent"
    // HRESULT. Check membership instead of masking E_FAIL on a partial retry.
    let mut found = GUID::zeroed();
    unsafe { categories.FindClosestCategory(clsid, &mut found, &[category])? };
    let has_category = found == *category;
    let entries = unsafe { profiles.EnumProfiles(LANGID_ZH_CN)? };
    let mut entry = [TF_INPUTPROCESSORPROFILE::default()];
    let has_profile = loop {
        let mut count = 0;
        unsafe { entries.Next(&mut entry, &mut count)? };
        if count == 0 {
            break false;
        }
        let p = &entry[0];
        if p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR
            && p.clsid == *clsid
            && p.langid == LANGID_ZH_CN
            && p.guidProfile == PROFILE_GUID
        {
            break true;
        }
    };
    drop(entries);
    let unregister_profile =
        || unsafe { profiles.UnregisterProfile(clsid, LANGID_ZH_CN, &PROFILE_GUID, 0) };
    if !install {
        if has_category {
            unsafe { categories.UnregisterCategory(clsid, category, clsid)? };
        }
        if has_profile {
            unregister_profile()?;
        }
        return Ok(());
    }
    if has_category || has_profile {
        return Err(ERROR_ALREADY_EXISTS.into());
    }
    unsafe {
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
        categories
            .RegisterCategory(clsid, category, clsid)
            .map_err(|error| rollback_error(error, unregister_profile()))
    }
}

fn change_registration(install: bool, path: &[u16]) -> Result<()> {
    let root = format!(r"Software\Classes\CLSID\{{{TEXT_SERVICE_CLSID:?}}}");
    let server = wide(&format!(r"{root}\InprocServer32"));
    let root = wide(&root);
    let server = PCWSTR(server.as_ptr());
    let root = PCWSTR(root.as_ptr());
    let current = read_server(root, REG_SAM_FLAGS::default())?;
    let peer = peer_server(root)?;
    let folders = if cfg!(target_pointer_width = "64") {
        ["x64", "x86"]
    } else {
        ["x86", "x64"]
    };
    let scope = registration_scope(install, path, current.as_deref(), peer.as_deref(), folders)?;
    let machine = HKEY_LOCAL_MACHINE;
    let remove_keys = || unsafe {
        let status = RegDeleteKeyW(machine, server);
        // The first write may have failed before creating InprocServer32.
        if !install || status != ERROR_FILE_NOT_FOUND {
            status.ok()?;
        }
        RegDeleteKeyW(machine, root).ok()
    };
    if !install {
        if scope == Scope::ComAndTsf {
            change_tsf(false, path)?;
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
    let result = (|| {
        let mut terminated = path.to_vec();
        terminated.push(0);
        write(PCWSTR::null(), &terminated)?;
        write(w!("ThreadingModel"), &wide("Apartment"))?;
        if scope == Scope::ComAndTsf {
            change_tsf(true, path)?;
        }
        Ok(())
    })();
    result.map_err(|error| rollback_error(error, remove_keys()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn requires_one_complete_reg_sz_within_the_reported_byte_count() {
        let path = r"C:\Graver-Dev\x64\graver_tsf.dll";
        let mut data = wide(path);
        let bytes = (data.len() * 2) as u32;
        data.push(0);
        assert_eq!(
            server_value(data.clone(), REG_SZ, bytes).unwrap(),
            utf16(path)
        );
        for size in [0, bytes - 2, bytes - 1, bytes + 2, bytes + 4] {
            assert!(server_value(data.clone(), REG_SZ, size).is_err());
        }
        assert!(server_value(data, REG_EXPAND_SZ, bytes).is_err());
        assert!(server_value(vec![0], REG_SZ, 2).is_err());
    }

    #[test]
    fn accepts_equivalent_dll_paths() {
        let dll = utf16(r"C:\Graver-Dev\x64\graver_tsf.dll");
        for stored in [
            r"c:\GRAVER-DEV\X64\Graver_Tsf.DLL",
            r"C:/Graver-Dev/./old/../x64/graver_tsf.dll",
            r"\\?\C:\Graver-Dev\x64\graver_tsf.dll",
        ] {
            verify_server(&utf16(stored), &dll).unwrap();
        }
        verify_server(
            &utf16("C:\\Gr\u{e4}ver\\Ime.dll"),
            &utf16("c:\\GR\u{c4}VER\\IME.DLL"),
        )
        .unwrap();
        verify_server(
            &utf16(r"\\?\UNC\host\share\Graver.dll"),
            &utf16(r"\\HOST\share\graver.dll"),
        )
        .unwrap();
    }

    #[test]
    fn refuses_other_installations_and_ambiguous_values() {
        let dll = utf16(r"C:\Graver-Dev\x64\graver_tsf.dll");
        for stored in [
            r"D:\Graver-Dev\x64\graver_tsf.dll",
            r"C:\Graver-Dev\x86\graver_tsf.dll",
            r"C:\Graver-Dev\x64\graver_tsf.dll.bak",
            r"C:Graver-Dev\x64\graver_tsf.dll",
            r"\\.\C:\Graver-Dev\x64\graver_tsf.dll",
            r"\\?\C:\other\..\Graver-Dev\x64\graver_tsf.dll",
            r"C:\..\Graver-Dev\x64\graver_tsf.dll",
            r"C:\Graver-Dev.\x64\graver_tsf.dll",
            "C:\\Graver-Dev\\x64\\graver_tsf.dll\0other",
            "",
        ] {
            assert!(verify_server(&utf16(stored), &dll).is_err(), "{stored:?}");
        }
        let mut malformed = dll.clone();
        malformed[3] = 0xd800;
        assert!(verify_server(&malformed, &malformed).is_err());
    }

    #[test]
    fn only_first_install_and_last_removal_change_shared_tsf() {
        let x64 = utf16(r"C:\Graver-Dev\x64\graver_tsf.dll");
        let x86 = utf16(r"c:/GRAVER-DEV/x86/Graver_Tsf.DLL");
        for (local, peer, folders) in [(&x64, &x86, ["x64", "x86"]), (&x86, &x64, ["x86", "x64"])] {
            assert_eq!(
                registration_scope(true, local, None, None, folders).unwrap(),
                Scope::ComAndTsf
            );
            assert_eq!(
                registration_scope(true, local, None, Some(peer), folders).unwrap(),
                Scope::ComOnly
            );
            assert_eq!(
                registration_scope(false, local, Some(local), Some(peer), folders).unwrap(),
                Scope::ComOnly
            );
            assert_eq!(
                registration_scope(false, local, Some(local), None, folders).unwrap(),
                Scope::ComAndTsf
            );
        }
    }

    #[test]
    fn never_replaces_or_removes_an_unowned_registration() {
        let local = utf16(r"C:\Graver-Dev\x64\graver_tsf.dll");
        let foreign = utf16(r"D:\Other\x64\graver_tsf.dll");
        let folders = ["x64", "x86"];
        assert!(registration_scope(true, &local, Some(&local), None, folders).is_err());
        assert!(registration_scope(true, &local, Some(&foreign), None, folders).is_err());
        assert!(registration_scope(false, &local, None, None, folders).is_err());
        assert_eq!(
            registration_scope(false, &local, Some(&foreign), None, folders)
                .unwrap_err()
                .code(),
            E_ACCESSDENIED
        );
    }

    #[test]
    fn refuses_to_pair_with_a_foreign_or_invalid_view() {
        let local = utf16(r"C:\Graver-Dev\x64\graver_tsf.dll");
        let folders = ["x64", "x86"];
        for peer in [
            r"C:\Other\x86\graver_tsf.dll",
            r"C:\Graver-Dev\x86\other.dll",
            r"C:\Graver-Dev\x64\graver_tsf.dll",
            "",
        ] {
            let peer = utf16(peer);
            assert!(registration_scope(true, &local, None, Some(&peer), folders).is_err());
            assert!(registration_scope(false, &local, Some(&local), Some(&peer), folders).is_err());
        }
    }
}
