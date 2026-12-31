//! InputScope belongs to the selection, not necessarily the host HWND.
use std::{cell::Cell, mem::ManuallyDrop, rc::Rc};
use windows::{
    Win32::{System::Com::CoTaskMemFree, UI::TextServices::*},
    core::{IUnknown, Interface, Result, implement},
};

pub(super) fn permits_input(context: &ITfContext, client_id: u32) -> bool {
    if let Ok(manager) = context.cast::<ITfCompartmentMgr>() {
        for guid in [
            GUID_COMPARTMENT_KEYBOARD_DISABLED,
            GUID_COMPARTMENT_EMPTYCONTEXT,
        ] {
            if let Ok(value) = unsafe { manager.GetCompartment(&guid).and_then(|c| c.GetValue()) }
                && i32::try_from(&value).unwrap_or(0) != 0
            {
                return false;
            }
        }
    }
    let permitted = Rc::new(Cell::new(false));
    let edit: ITfEditSession = CheckScope {
        context: context.clone(),
        permitted: permitted.clone(),
    }
    .into();
    unsafe { context.RequestEditSession(client_id, &edit, TF_ES_READ | TF_ES_SYNC) }
        .is_ok_and(|hr| hr.is_ok())
        && permitted.get()
}

#[implement(ITfEditSession)]
struct CheckScope {
    context: ITfContext,
    permitted: Rc<Cell<bool>>,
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
                        return Ok(());
                    }
                }
            }
            self.permitted.set(true);
            Ok(())
        })
    }
}
