//! The audio effect itself, as a hand-written COM object.
//!
//! Windows' audio engine may aggregate effects: it then answers for our
//! identity and owns our lifetime. The `windows` crate cannot build such an
//! object, so the layout is spelled out here.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED,
    HANDLE, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

use crate::format::Format;
use crate::{CLSID_SUZU, IN_USE, guard};

/// The first five fields are what COM sees: a pointer to any of them is an
/// interface. `slot` numbers say how far each is from the start.
#[repr(C)]
struct Apo {
    /// Our own `IUnknown`, which never asks `outer`.
    own: &'static IUnknown_Vtbl,
    object: &'static IAudioProcessingObject_Vtbl,
    realtime: &'static IAudioProcessingObjectRT_Vtbl,
    configuration: &'static IAudioProcessingObjectConfiguration_Vtbl,
    effects: &'static IAudioSystemEffects2_Vtbl,

    references: AtomicU32,
    /// The object that owns this one, or null. It is not counted, as COM asks.
    outer: *mut c_void,
    initialized: AtomicBool,
    locked: AtomicBool,
    channels: AtomicU32,
    max_frames: AtomicU32,
}

const OBJECT: usize = 1;
const REALTIME: usize = 2;
const CONFIGURATION: usize = 3;
const EFFECTS: usize = 4;

/// The `IUnknown` part of the interface in `SLOT`.
const fn unknown<const SLOT: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: query_interface::<SLOT>,
        AddRef: add_ref::<SLOT>,
        Release: release::<SLOT>,
    }
}

static OWN_VTABLE: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: own_query_interface,
    AddRef: own_add_ref,
    Release: own_release,
};
static OBJECT_VTABLE: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: unknown::<OBJECT>(),
    Reset: reset,
    GetLatency: get_latency,
    GetRegistrationProperties: get_registration_properties,
    Initialize: initialize,
    IsInputFormatSupported: is_format_supported,
    IsOutputFormatSupported: is_format_supported,
    GetInputChannelCount: get_input_channel_count,
};
static REALTIME_VTABLE: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: unknown::<REALTIME>(),
    APOProcess: process,
    CalcInputFrames: same_frames,
    CalcOutputFrames: same_frames,
};
static CONFIGURATION_VTABLE: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl {
        base__: unknown::<CONFIGURATION>(),
        LockForProcess: lock_for_process,
        UnlockForProcess: unlock_for_process,
    };
static EFFECTS_VTABLE: IAudioSystemEffects2_Vtbl = IAudioSystemEffects2_Vtbl {
    base__: IAudioSystemEffects_Vtbl {
        base__: unknown::<EFFECTS>(),
    },
    GetEffectsList: get_effects_list,
};

/// Makes a new effect. `outer` aggregates it when it is not null.
///
/// # Safety
/// `outer` must be null or live, and `object` valid for writes.
pub unsafe fn create(outer: *mut c_void, interface: &GUID, object: *mut *mut c_void) -> HRESULT {
    // The owner must get our own `IUnknown`, or it could never free us.
    if !outer.is_null() && *interface != IUnknown::IID {
        return CLASS_E_NOAGGREGATION;
    }
    let apo = Box::into_raw(Box::new(Apo {
        own: &OWN_VTABLE,
        object: &OBJECT_VTABLE,
        realtime: &REALTIME_VTABLE,
        configuration: &CONFIGURATION_VTABLE,
        effects: &EFFECTS_VTABLE,
        references: AtomicU32::new(1),
        outer,
        initialized: AtomicBool::new(false),
        locked: AtomicBool::new(false),
        channels: AtomicU32::new(0),
        max_frames: AtomicU32::new(0),
    }));
    IN_USE.fetch_add(1, Ordering::SeqCst);
    // SAFETY: `apo` is live with one reference, which `own_release` gives up
    // again. If the query failed, that frees it.
    unsafe {
        let result = own_query_interface(apo.cast(), interface, object);
        own_release(apo.cast());
        result
    }
}

/// From an interface pointer back to the object.
///
/// # Safety
/// `this` must be the interface in `SLOT` of a live `Apo`.
unsafe fn from_slot<'a, const SLOT: usize>(this: *mut c_void) -> &'a Apo {
    // SAFETY: the interfaces are pointers in a row from the start of the struct.
    unsafe { &*this.cast::<*const c_void>().sub(SLOT).cast::<Apo>() }
}

impl Apo {
    /// Whoever answers for our identity: the owner, or ourselves.
    fn identity(&self) -> *mut c_void {
        if self.outer.is_null() {
            (&raw const *self).cast_mut().cast()
        } else {
            self.outer
        }
    }
}

// Our own IUnknown

unsafe extern "system" fn own_query_interface(
    this: *mut c_void,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if interface.is_null() || object.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the start of a live `Apo`, and both pointers are valid.
    // The new reference goes through the interface that is handed out, so an
    // owner counts it when there is one.
    unsafe {
        object.write(std::ptr::null_mut());
        let slot = match *interface {
            IUnknown::IID => 0,
            IAudioProcessingObject::IID => OBJECT,
            IAudioProcessingObjectRT::IID => REALTIME,
            IAudioProcessingObjectConfiguration::IID => CONFIGURATION,
            IAudioSystemEffects::IID | IAudioSystemEffects2::IID => EFFECTS,
            _ => return E_NOINTERFACE,
        };
        let found: *mut c_void = this.cast::<*const c_void>().add(slot).cast();
        let vtable = *found.cast::<*const IUnknown_Vtbl>();
        ((*vtable).AddRef)(found);
        object.write(found);
        S_OK
    }
}

unsafe extern "system" fn own_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is the start of a live `Apo`.
    let apo = unsafe { from_slot::<0>(this) };
    apo.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn own_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is the start of a live `Apo`. The last reference is gone
    // when the count reaches zero, so nobody else can reach the box.
    unsafe {
        let left = from_slot::<0>(this)
            .references
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            drop(Box::from_raw(this.cast::<Apo>()));
            IN_USE.fetch_sub(1, Ordering::SeqCst);
        }
        left
    }
}

// The IUnknown of every other interface

unsafe extern "system" fn query_interface<const SLOT: usize>(
    this: *mut c_void,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: `this` is a live interface, and its identity lives as long.
    unsafe {
        let identity = from_slot::<SLOT>(this).identity();
        let vtable = *identity.cast::<*const IUnknown_Vtbl>();
        ((*vtable).QueryInterface)(identity, interface, object)
    }
}

unsafe extern "system" fn add_ref<const SLOT: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `query_interface`.
    unsafe {
        let identity = from_slot::<SLOT>(this).identity();
        let vtable = *identity.cast::<*const IUnknown_Vtbl>();
        ((*vtable).AddRef)(identity)
    }
}

unsafe extern "system" fn release<const SLOT: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `query_interface`.
    unsafe {
        let identity = from_slot::<SLOT>(this).identity();
        let vtable = *identity.cast::<*const IUnknown_Vtbl>();
        ((*vtable).Release)(identity)
    }
}

// IAudioProcessingObject

unsafe extern "system" fn reset(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn get_latency(_this: *mut c_void, time: *mut i64) -> HRESULT {
    if time.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null, and COM passes valid pointers.
    unsafe { time.write(0) };
    S_OK
}

unsafe extern "system" fn get_registration_properties(
    _this: *mut c_void,
    properties: *mut *mut APO_REG_PROPERTIES,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        if properties.is_null() {
            return E_POINTER;
        }
        // SAFETY: `properties` is valid for writes. The memory is large enough
        // and aligned, is filled before it is handed out, and the caller frees
        // it with `CoTaskMemFree`.
        unsafe {
            properties.write(std::ptr::null_mut());
            let memory =
                CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()).cast::<APO_REG_PROPERTIES>();
            if memory.is_null() {
                return E_OUTOFMEMORY;
            }
            memory.write(registration());
            properties.write(memory);
        }
        S_OK
    })
}

/// What `suzu-setup` also writes to the registry.
pub fn registration() -> APO_REG_PROPERTIES {
    APO_REG_PROPERTIES {
        clsid: CLSID_SUZU,
        Flags: APO_FLAG(APO_FLAG_DEFAULT.0 | APO_FLAG_INPLACE.0),
        szFriendlyName: wide("Suzu EQ"),
        szCopyrightInfo: wide("Suzu"),
        u32MajorVersion: 1,
        u32MinorVersion: 0,
        u32MinInputConnections: 1,
        u32MaxInputConnections: 1,
        u32MinOutputConnections: 1,
        u32MaxOutputConnections: 1,
        u32MaxInstances: u32::MAX,
        u32NumAPOInterfaces: 1,
        iidAPOInterfaceList: [IAudioProcessingObject::IID],
    }
}

fn wide(text: &str) -> [u16; 256] {
    let mut out = [0; 256];
    // The last place stays zero.
    for (to, from) in out[..255].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
    out
}

unsafe extern "system" fn initialize(this: *mut c_void, size: u32, data: *const u8) -> HRESULT {
    if size > 0 && data.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live interface in this slot.
    let apo = unsafe { from_slot::<OBJECT>(this) };
    // The data tells which output this is. Passing sound through needs none.
    if apo.initialized.swap(true, Ordering::AcqRel) {
        return APOERR_ALREADY_INITIALIZED;
    }
    S_OK
}

/// The same for input and output, since both must be alike.
unsafe extern "system" fn is_format_supported(
    _this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    supported: *mut *mut c_void,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        if supported.is_null() {
            return E_POINTER;
        }
        // SAFETY: `supported` is valid for writes, and the others are null or
        // live. What is handed out gets a reference for the caller.
        unsafe {
            supported.write(std::ptr::null_mut());
            if requested.is_null() {
                return E_POINTER;
            }
            let hand_out = |media: *mut c_void| {
                if let Some(media) = IAudioMediaType::from_raw_borrowed(&media) {
                    supported.write(media.clone().into_raw());
                }
            };
            let wanted = Format::read(requested);
            let other = Format::read(opposite);
            if wanted.is_some() && (opposite.is_null() || wanted == other) {
                hand_out(requested);
                S_OK
            } else if other.is_some() {
                // Not this one, but the format on the other side would do.
                hand_out(opposite);
                S_FALSE
            } else {
                APOERR_FORMAT_NOT_SUPPORTED
            }
        }
    })
}

unsafe extern "system" fn get_input_channel_count(this: *mut c_void, count: *mut u32) -> HRESULT {
    if count.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live interface in this slot, and `count` is valid.
    unsafe {
        let apo = from_slot::<OBJECT>(this);
        count.write(apo.channels.load(Ordering::Acquire));
    }
    S_OK
}

// IAudioProcessingObjectConfiguration

unsafe extern "system" fn lock_for_process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const APO_CONNECTION_DESCRIPTOR,
    outputs: u32,
    output: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    guard(E_UNEXPECTED, || {
        // SAFETY: `this` is a live interface in this slot. Every pointer is
        // checked before it is followed, and is valid when it is not null.
        unsafe {
            let apo = from_slot::<CONFIGURATION>(this);
            if !apo.initialized.load(Ordering::Acquire) {
                return APOERR_NOT_INITIALIZED;
            }
            if apo.locked.load(Ordering::Acquire) {
                return APOERR_APO_LOCKED;
            }
            if inputs != 1 || outputs != 1 {
                return APOERR_NUM_CONNECTIONS_INVALID;
            }
            if input.is_null() || output.is_null() || (*input).is_null() || (*output).is_null() {
                return E_POINTER;
            }
            let (input, output) = (&**input, &**output);
            let format = |descriptor: &APO_CONNECTION_DESCRIPTOR| {
                let media = descriptor.pFormat.as_ref().map(Interface::as_raw);
                Format::read(media.unwrap_or_default())
            };
            let (Some(format_in), Some(format_out)) = (format(input), format(output)) else {
                return APOERR_FORMAT_NOT_SUPPORTED;
            };
            if format_in != format_out {
                return APOERR_INVALID_CONNECTION_FORMAT;
            }
            if output.u32MaxFrameCount < input.u32MaxFrameCount {
                return APOERR_INVALID_OUTPUT_MAXFRAMECOUNT;
            }
            apo.channels.store(format_in.channels, Ordering::Release);
            apo.max_frames
                .store(input.u32MaxFrameCount, Ordering::Release);
            apo.locked.store(true, Ordering::Release);
            S_OK
        }
    })
}

unsafe extern "system" fn unlock_for_process(this: *mut c_void) -> HRESULT {
    // SAFETY: `this` is a live interface in this slot.
    let apo = unsafe { from_slot::<CONFIGURATION>(this) };
    if apo.locked.swap(false, Ordering::AcqRel) {
        S_OK
    } else {
        APOERR_ALREADY_UNLOCKED
    }
}

// IAudioProcessingObjectRT. Nothing below may allocate, lock or wait.

unsafe extern "system" fn process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const APO_CONNECTION_PROPERTY,
    outputs: u32,
    output: *mut *mut APO_CONNECTION_PROPERTY,
) {
    guard((), || {
        // SAFETY: `this` is a live interface in this slot. Windows passes the
        // connections it locked, whose buffers hold `max_frames` frames each.
        unsafe {
            let apo = from_slot::<REALTIME>(this);
            if inputs == 0 || outputs == 0 || input.is_null() || output.is_null() {
                return;
            }
            let (input, output) = (*input, *output);
            if input.is_null() || output.is_null() {
                return;
            }
            let (from, frames, flags) = (
                (*input).pBuffer as *const f32,
                (*input).u32ValidFrameCount,
                (*input).u32BufferFlags,
            );
            let to = (*output).pBuffer as *mut f32;
            let fits = frames <= apo.max_frames.load(Ordering::Relaxed);
            if !apo.locked.load(Ordering::Relaxed) || !fits || to.is_null() {
                (*output).u32ValidFrameCount = 0;
                (*output).u32BufferFlags = BUFFER_INVALID;
                return;
            }
            let samples = frames as usize * apo.channels.load(Ordering::Relaxed) as usize;
            if flags == BUFFER_VALID && !from.is_null() {
                // Input and output are often the same buffer.
                if from != to.cast_const() {
                    std::ptr::copy(from, to, samples);
                }
            } else if flags == BUFFER_SILENT {
                // The buffer may hold anything then.
                std::ptr::write_bytes(to, 0, samples);
            }
            (*output).u32ValidFrameCount = frames;
            (*output).u32BufferFlags = flags;
        }
    });
}

unsafe extern "system" fn same_frames(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

// IAudioSystemEffects2

/// None to list: sound passes through unchanged.
unsafe extern "system" fn get_effects_list(
    _this: *mut c_void,
    effects: *mut *mut GUID,
    count: *mut u32,
    _changed: HANDLE,
) -> HRESULT {
    if effects.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: neither is null, and COM passes valid pointers.
    unsafe {
        effects.write(std::ptr::null_mut());
        count.write(0);
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interfaces_are_where_their_numbers_say() {
        let pointer = size_of::<*const c_void>();
        assert_eq!(std::mem::offset_of!(Apo, own), 0);
        assert_eq!(std::mem::offset_of!(Apo, object), OBJECT * pointer);
        assert_eq!(std::mem::offset_of!(Apo, realtime), REALTIME * pointer);
        assert_eq!(
            std::mem::offset_of!(Apo, configuration),
            CONFIGURATION * pointer
        );
        assert_eq!(std::mem::offset_of!(Apo, effects), EFFECTS * pointer);
    }

    #[test]
    fn a_panic_stays_inside() {
        assert_eq!(guard(7, || panic!("on purpose")), 7);
    }
}
