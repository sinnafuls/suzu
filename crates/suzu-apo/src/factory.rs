//! The class factory. There is one, and it is never freed.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, E_UNEXPECTED, S_OK};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Vtbl};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

use crate::{IN_USE, apo, guard};

#[repr(C)]
struct Factory(&'static IClassFactory_Vtbl);

static FACTORY: Factory = Factory(&IClassFactory_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: query_interface,
        AddRef: add_ref,
        Release: release,
    },
    CreateInstance: create_instance,
    LockServer: lock_server,
});

/// # Safety
/// `object` must be valid for writes.
pub unsafe fn query(interface: &GUID, object: *mut *mut c_void) -> HRESULT {
    let known = *interface == IUnknown::IID || *interface == IClassFactory::IID;
    let found = if known {
        IN_USE.fetch_add(1, Ordering::SeqCst);
        (&raw const FACTORY).cast_mut().cast()
    } else {
        std::ptr::null_mut()
    };
    // SAFETY: promised by the caller.
    unsafe { object.write(found) };
    if known { S_OK } else { E_NOINTERFACE }
}

unsafe extern "system" fn query_interface(
    _this: *mut c_void,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if interface.is_null() || object.is_null() {
        return E_POINTER;
    }
    // SAFETY: neither is null, and COM passes valid pointers.
    unsafe { query(&*interface, object) }
}

// The factory is static, so its references only keep the DLL loaded.
unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    IN_USE.fetch_add(1, Ordering::SeqCst);
    2
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    IN_USE.fetch_sub(1, Ordering::SeqCst);
    1
}

unsafe extern "system" fn create_instance(
    _this: *mut c_void,
    outer: *mut c_void,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        if object.is_null() {
            return E_POINTER;
        }
        // SAFETY: `object` is not null, `interface` is checked, and `outer` is
        // null or the object that will own the new one.
        unsafe {
            object.write(std::ptr::null_mut());
            if interface.is_null() {
                return E_POINTER;
            }
            apo::create(outer, &*interface, object)
        }
    })
}

unsafe extern "system" fn lock_server(_this: *mut c_void, lock: BOOL) -> HRESULT {
    if lock.as_bool() {
        IN_USE.fetch_add(1, Ordering::SeqCst);
    } else {
        IN_USE.fetch_sub(1, Ordering::SeqCst);
    }
    S_OK
}
