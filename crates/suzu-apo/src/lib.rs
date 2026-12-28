//! Suzu's audio engine: a DLL that Windows' audio service loads.
//!
//! It plays what `active.toml` says, and passes sound through unchanged when
//! that says nothing. A fault in here stops all sound on the PC, so every entry
//! point catches panics and checks its pointers.

// The linker would like these exports marked private, which only matters for an
// import library that nobody uses.
#![allow(linker_messages)]

mod apo;
mod factory;
mod format;
mod handover;
mod worker;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK,
};
use windows::core::{GUID, HRESULT};

pub use apo::registration;
#[doc(hidden)]
pub use worker::use_folder;

/// Suzu's effect, as registered with Windows.
pub const CLSID_SUZU: GUID = GUID::from_u128(0xe84fd9d9_d2bb_4827_b46b_e60add7e5a2e);

/// Objects and locks that need this DLL to stay loaded.
static IN_USE: AtomicU32 = AtomicU32::new(0);

/// Runs an entry point. A panic must never unwind into Windows.
fn guard<T>(after_panic: T, body: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or(after_panic)
}

/// Windows asks for the class factory here.
///
/// # Safety
/// As COM promises: valid pointers, or null.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        if object.is_null() {
            return E_POINTER;
        }
        // SAFETY: `object` is not null, and COM passes valid pointers.
        unsafe {
            object.write(std::ptr::null_mut());
            if class.is_null() || interface.is_null() {
                return E_POINTER;
            }
            if *class != CLSID_SUZU {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            factory::query(&*interface, object)
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if IN_USE.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
