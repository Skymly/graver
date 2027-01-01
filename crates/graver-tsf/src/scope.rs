//! InputScope belongs to the selection, not necessarily the host HWND.
use std::{cell::Cell, mem::ManuallyDrop, rc::Rc};
use windows::{
    Win32::{System::Com::CoTaskMemFree, UI::TextServices::*},
    core::{IUnknown, Interface, Result, implement},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Allowed,
    Blocked,
    Unavailable,
}

pub(super) fn check(context: &ITfContext, client_id: u32) -> Scope {
    if let Ok(manager) = context.cast::<ITfCompartmentMgr>() {
        for guid in [
            GUID_COMPARTMENT_KEYBOARD_DISABLED,
            GUID_COMPARTMENT_EMPTYCONTEXT,
        ] {
            if let Ok(value) = unsafe { manager.GetCompartment(&guid).and_then(|c| c.GetValue()) }
                && i32::try_from(&value).unwrap_or(0) != 0
            {
                return Scope::Blocked;
            }
        }
    }
    let result = Rc::new(Cell::new(None));
    let edit: ITfEditSession = CheckScope {
        context: context.clone(),
        result: result.clone(),
    }
    .into();
    let status = unsafe { context.RequestEditSession(client_id, &edit, TF_ES_READ | TF_ES_SYNC) };
    observation(status, result.get())
}

fn observation(status: Result<windows_core::HRESULT>, selection: Option<Scope>) -> Scope {
    match (status, selection) {
        (_, Some(Scope::Blocked)) => Scope::Blocked,
        (Ok(windows::Win32::Foundation::S_OK), Some(scope)) => scope,
        _ => Scope::Unavailable,
    }
}

#[implement(ITfEditSession)]
struct CheckScope {
    context: ITfContext,
    result: Rc<Cell<Option<Scope>>>,
}

impl ITfEditSession_Impl for CheckScope_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::com(|| {
            let mut selection = TF_SELECTION::default();
            let mut fetched = 0;
            unsafe {
                let result = self.context.GetSelection(
                    ec,
                    TF_DEFAULT_SELECTION,
                    std::slice::from_mut(&mut selection),
                    &mut fetched,
                );
                let range = ManuallyDrop::take(&mut selection.range);
                result?;
                if fetched == 0 {
                    return Ok(());
                }
                let Some(range) = range else { return Ok(()) };
                if let Ok(property) = self.context.GetAppProperty(&GUID_PROP_INPUTSCOPE)
                    && let Ok(value) = property.GetValue(ec, &range)
                    && let Ok(object) = IUnknown::try_from(&value)
                    && let Ok(scope) = object.cast::<ITfInputScope>()
                {
                    let mut ptr = std::ptr::null_mut();
                    let mut count = 0;
                    scope.GetInputScopes(&mut ptr, &mut count)?;
                    // GetInputScopes returns a COM task-allocated array.
                    let sensitive = count > 0
                        && (ptr.is_null()
                            || count > 256
                            || std::slice::from_raw_parts(ptr, count as usize)
                                .iter()
                                .any(|s| {
                                    matches!(
                                        *s,
                                        IS_PASSWORD
                                            | IS_PRIVATE
                                            | IS_NUMERIC_PIN
                                            | IS_NUMERIC_PASSWORD
                                            | IS_ALPHANUMERIC_PIN
                                            | IS_ALPHANUMERIC_PIN_SET
                                    )
                                }));
                    CoTaskMemFree(Some(ptr.cast()));
                    if sensitive {
                        self.result.set(Some(Scope::Blocked));
                        return Ok(());
                    }
                }
            }
            self.result.set(Some(Scope::Allowed));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_FAIL, S_OK};

    #[test]
    fn sync_lock_denial_and_empty_selection_do_not_imply_sensitive_input() {
        assert_eq!(observation(Err(E_FAIL.into()), None), Scope::Unavailable);
        assert_eq!(observation(Ok(E_FAIL), None), Scope::Unavailable);
        assert_eq!(observation(Ok(S_OK), None), Scope::Unavailable);
        assert_eq!(observation(Ok(S_OK), Some(Scope::Allowed)), Scope::Allowed);
        assert_eq!(observation(Ok(S_OK), Some(Scope::Blocked)), Scope::Blocked);
    }
}
