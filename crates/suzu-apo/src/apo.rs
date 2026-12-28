//! The audio effect itself, as a hand-written COM object.
//!
//! Windows' audio engine may aggregate effects: it then answers for our
//! identity and owns our lifetime. The `windows` crate cannot build such an
//! object, so the layout is spelled out here.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use suzu_core::{Chain, Processor};

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED,
    HANDLE, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::PKEY_AudioEndpoint_GUID;
use windows::Win32::Media::KernelStreaming::AUDIO_EFFECT_TYPE_EQUALIZER;
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

use crate::format::Format;
use crate::handover::Receiver;
use crate::worker::{Output, Worker, is_guid};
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
    /// The `{guid}` of the output, if Windows told us.
    output: OnceLock<String>,
    channels: AtomicU32,
    max_frames: AtomicU32,
    /// One of the four below. Whoever moves it out of `UNLOCKED` or `LOCKED` has
    /// `sound` to itself until it moves it back.
    phase: AtomicU32,
    sound: UnsafeCell<Option<Sound>>,
    /// After a panic it only passes sound through, for good.
    broken: AtomicBool,
}

const UNLOCKED: u32 = 0;
const LOCKED: u32 = 1;
const PROCESSING: u32 = 2;
const CHANGING: u32 = 3;

/// What `LockForProcess` prepares, so that `APOProcess` need not allocate.
struct Sound {
    processor: Processor,
    /// `None` when the output is not known, and so has no EQ.
    news: Option<(Receiver<Chain>, Worker)>,
}

impl Sound {
    fn new(output: Option<&String>, format: Format) -> Option<Self> {
        let sample_rate = f64::from(format.rate);
        let started = output.and_then(|guid| {
            let output = Output {
                guid: guid.clone(),
                sample_rate,
                channels: format.channels,
            };
            Worker::start(output).ok()
        });
        let (chain, news) = match started {
            Some((worker, chain, receiver)) => (chain, Some((receiver, worker))),
            None => (Chain::flat(sample_rate).ok()?, None),
        };
        Some(Self {
            processor: Processor::new(chain),
            news,
        })
    }

    /// Runs on the audio thread. Returns whether there is anything to hear.
    fn process(&mut self, samples: &mut [f32], channels: usize, silent: bool) -> bool {
        if let Some((receiver, _)) = &mut self.news
            && let Some(chain) = receiver.take()
        {
            // It fails only for another sample rate, which the worker never uses.
            let _ = self.processor.set_chain(chain);
        }
        // Bit for bit what came in, also when that is over full scale.
        if self.processor.is_flat() {
            return !silent;
        }
        let quiet = silent && self.processor.has_died_away();
        if quiet {
            return false;
        }
        self.processor.process(samples, channels);
        for sample in samples {
            *sample = sample.clamp(-1.0, 1.0);
        }
        true
    }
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
        output: OnceLock::new(),
        channels: AtomicU32::new(0),
        max_frames: AtomicU32::new(0),
        phase: AtomicU32::new(UNLOCKED),
        sound: UnsafeCell::new(None),
        broken: AtomicBool::new(false),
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

    /// On an error it returns the phase that was found instead.
    fn change_phase(&self, from: u32, to: u32) -> Result<u32, u32> {
        self.phase
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Relaxed)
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
            // This ends the worker too, if Windows forgot to unlock.
            let apo = Box::from_raw(this.cast::<Apo>());
            guard((), || drop(apo));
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
    if apo.initialized.swap(true, Ordering::AcqRel) {
        return APOERR_ALREADY_INITIALIZED;
    }
    // Without a known output it still passes sound through.
    // SAFETY: `data` holds `size` bytes.
    if let Some(guid) = guard(None, || unsafe { output_guid(size, data) }) {
        let _ = apo.output.set(guid);
    }
    S_OK
}

/// Which output this effect is for.
///
/// # Safety
/// `data` must be valid for `size` bytes, as Windows fills them.
unsafe fn output_guid(size: u32, data: *const u8) -> Option<String> {
    // The later versions of this structure only add to the end.
    if (size as usize) < size_of::<APOInitSystemEffects>() {
        return None;
    }
    // SAFETY: both fields are inside the data. Neither has to be aligned. The
    // property store stays Windows' own, and lives until this call returns.
    unsafe {
        let base = data.cast::<APOInitBaseStruct>().read_unaligned();
        if base.cbSize != size || base.clsid != CLSID_SUZU {
            return None;
        }
        let at = std::mem::offset_of!(APOInitSystemEffects, pAPOEndpointProperties);
        let store = data.add(at).cast::<*mut c_void>().read_unaligned();
        let store = IPropertyStore::from_raw_borrowed(&store)?;
        let guid = store.GetValue(&PKEY_AudioEndpoint_GUID).ok()?.to_string();
        is_guid(&guid).then_some(guid)
    }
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
            if apo.phase.load(Ordering::Acquire) != UNLOCKED {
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
            if apo.change_phase(UNLOCKED, CHANGING).is_err() {
                return APOERR_APO_LOCKED;
            }
            // SAFETY: this phase gives us `sound`.
            let sound = guard(None, || Sound::new(apo.output.get(), format_in));
            let ready = sound.is_some();
            *apo.sound.get() = sound;
            let phase = if ready { LOCKED } else { UNLOCKED };
            apo.phase.store(phase, Ordering::Release);
            if ready { S_OK } else { E_UNEXPECTED }
        }
    })
}

unsafe extern "system" fn unlock_for_process(this: *mut c_void) -> HRESULT {
    // SAFETY: `this` is a live interface in this slot.
    let apo = unsafe { from_slot::<CONFIGURATION>(this) };
    while let Err(phase) = apo.change_phase(LOCKED, CHANGING) {
        // Windows should not do this during `APOProcess`, but if it does, that
        // is over in a moment.
        if phase != PROCESSING {
            return APOERR_ALREADY_UNLOCKED;
        }
        std::thread::yield_now();
    }
    // SAFETY: this phase gives us `sound`.
    let sound = unsafe { (*apo.sound.get()).take() };
    // Waits for the worker to end.
    guard((), || drop(sound));
    apo.phase.store(UNLOCKED, Ordering::Release);
    S_OK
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
            let sane = !to.is_null()
                && to.is_aligned()
                && from.is_aligned()
                && (flags == BUFFER_SILENT || flags == BUFFER_VALID && !from.is_null());
            if !sane || apo.change_phase(LOCKED, PROCESSING).is_err() {
                (*output).u32ValidFrameCount = 0;
                (*output).u32BufferFlags = BUFFER_INVALID;
                return;
            }
            let _back = BackToLocked(&apo.phase);
            if frames > apo.max_frames.load(Ordering::Relaxed) {
                (*output).u32ValidFrameCount = 0;
                (*output).u32BufferFlags = BUFFER_INVALID;
                return;
            }
            let channels = apo.channels.load(Ordering::Relaxed) as usize;
            let count = frames as usize * channels;
            let silent = flags == BUFFER_SILENT;
            if silent {
                // The buffer may hold anything then.
                std::ptr::write_bytes(to, 0, count);
            } else if from != to.cast_const() {
                std::ptr::copy(from, to, count);
            }
            // From here on the output is sound as it came in, so a panic below
            // leaves something to play.
            (*output).u32ValidFrameCount = frames;
            (*output).u32BufferFlags = flags;
            if apo.broken.load(Ordering::Relaxed) {
                return;
            }
            let samples = std::slice::from_raw_parts_mut(to, count);
            // SAFETY: the phase gives us `sound`.
            let heard = guard(None, || {
                let sound = (*apo.sound.get()).as_mut()?;
                Some(sound.process(samples, channels, silent))
            });
            match heard {
                Some(true) => (*output).u32BufferFlags = BUFFER_VALID,
                Some(false) => {}
                None => apo.broken.store(true, Ordering::Relaxed),
            }
        }
    });
}

/// Ends `PROCESSING`, whichever way `APOProcess` returns.
struct BackToLocked<'a>(&'a AtomicU32);

impl Drop for BackToLocked<'_> {
    fn drop(&mut self) {
        self.0.store(LOCKED, Ordering::Release);
    }
}

unsafe extern "system" fn same_frames(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

// IAudioSystemEffects2

/// What Windows may tell apps about us: there is an equaliser.
unsafe extern "system" fn get_effects_list(
    _this: *mut c_void,
    effects: *mut *mut GUID,
    count: *mut u32,
    _changed: HANDLE,
) -> HRESULT {
    if effects.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: neither is null, and COM passes valid pointers. The memory is
    // large enough and aligned, and the caller frees it with `CoTaskMemFree`.
    unsafe {
        effects.write(std::ptr::null_mut());
        count.write(0);
        let list = CoTaskMemAlloc(size_of::<GUID>()).cast::<GUID>();
        if list.is_null() {
            return E_OUTOFMEMORY;
        }
        list.write(AUDIO_EFFECT_TYPE_EQUALIZER);
        effects.write(list);
        count.write(1);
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

    /// Whatever goes wrong with the EQ, the sound goes on without it.
    #[test]
    fn a_broken_eq_passes_sound_through() {
        let mut raw = std::ptr::null_mut();
        // SAFETY: a live object of our own, used by this thread alone.
        unsafe {
            create(std::ptr::null_mut(), &IUnknown::IID, &mut raw).unwrap();
            let apo = from_slot::<0>(raw);
            apo.channels.store(2, Ordering::Relaxed);
            apo.max_frames.store(480, Ordering::Relaxed);
            // Locked, but with nothing prepared, which cannot really happen.
            apo.phase.store(LOCKED, Ordering::Relaxed);
            let mut samples = [0.5_f32, -2.0, f32::NAN, 0.1];
            let bits = samples.map(f32::to_bits);
            let input = APO_CONNECTION_PROPERTY {
                pBuffer: samples.as_mut_ptr() as usize,
                u32ValidFrameCount: 2,
                u32BufferFlags: BUFFER_VALID,
                u32Signature: 0,
            };
            for _ in 0..2 {
                let mut output = input;
                let mut to = &raw mut output;
                let this = raw.cast::<*const c_void>().add(REALTIME).cast();
                process(this, 1, &(&raw const input), 1, &mut to);
                assert_eq!(samples.map(f32::to_bits), bits);
                assert_eq!(output.u32BufferFlags, BUFFER_VALID);
                assert_eq!(apo.phase.load(Ordering::Relaxed), LOCKED);
                assert!(apo.broken.load(Ordering::Relaxed));
            }
            own_release(raw);
        }
    }
}
