//! Loads the finished DLL and uses it as Windows' audio engine would, in this
//! process. Nothing is registered and no sound is played.
//!
//! `SUZU_APO_DLL` picks another DLL, such as the release build.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, s};

const CLSID: GUID = GUID::from_u128(0xe84fd9d9_d2bb_4827_b46b_e60add7e5a2e);
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

type GetClassObject =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;
type Export = unsafe extern "system" fn() -> isize;

fn dll_path() -> PathBuf {
    std::env::var_os("SUZU_APO_DLL").map_or_else(
        || {
            std::env::current_exe()
                .unwrap()
                .with_file_name("suzu_apo.dll")
        },
        PathBuf::from,
    )
}

struct Dll {
    class_object: GetClassObject,
    can_unload: CanUnload,
    /// One test at a time, since the DLL counts its objects.
    _turn: MutexGuard<'static, ()>,
}

impl Dll {
    fn load() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let module = LoadLibraryW(&HSTRING::from(dll_path().as_os_str())).unwrap();
            let get = GetProcAddress(module, s!("DllGetClassObject")).unwrap();
            let can = GetProcAddress(module, s!("DllCanUnloadNow")).unwrap();
            Self {
                class_object: std::mem::transmute::<Export, GetClassObject>(get),
                can_unload: std::mem::transmute::<Export, CanUnload>(can),
                _turn: turn,
            }
        }
    }

    fn unused(&self) -> bool {
        unsafe { (self.can_unload)() == S_OK }
    }

    fn factory(&self) -> IClassFactory {
        let mut raw = std::ptr::null_mut();
        unsafe {
            (self.class_object)(&CLSID, &IClassFactory::IID, &mut raw).unwrap();
            IClassFactory::from_raw(raw)
        }
    }

    fn effect(&self) -> Effect {
        let object: IAudioProcessingObject =
            unsafe { self.factory().CreateInstance(None) }.unwrap();
        Effect {
            realtime: object.cast().unwrap(),
            configuration: object.cast().unwrap(),
            object,
        }
    }
}

struct Effect {
    object: IAudioProcessingObject,
    realtime: IAudioProcessingObjectRT,
    configuration: IAudioProcessingObjectConfiguration,
}

impl Effect {
    fn lock(&self, input: &IAudioMediaType, output: &IAudioMediaType, frames: [u32; 2]) -> HRESULT {
        let descriptor = |media: &IAudioMediaType, frames| APO_CONNECTION_DESCRIPTOR {
            u32MaxFrameCount: frames,
            // The audio engine keeps its own reference.
            pFormat: ManuallyDrop::new(Some(media.clone())),
            u32Signature: u32::from_be_bytes(*b"ACDS"),
            ..Default::default()
        };
        let mut from = descriptor(input, frames[0]);
        let mut to = descriptor(output, frames[1]);
        let result = unsafe {
            let vtable = Interface::vtable(&self.configuration);
            (vtable.LockForProcess)(
                self.configuration.as_raw(),
                1,
                &(&raw const from),
                1,
                &(&raw const to),
            )
        };
        unsafe {
            ManuallyDrop::drop(&mut from.pFormat);
            ManuallyDrop::drop(&mut to.pFormat);
        }
        result
    }

    fn ready(dll: &Dll, channels: u32, frames: u32) -> Self {
        let effect = dll.effect();
        let media = media(FLOAT, channels, 32, 192_000.0);
        unsafe { effect.object.Initialize(&[]) }.unwrap();
        effect.lock(&media, &media, [frames, frames]).unwrap();
        effect
    }

    /// Returns the output's frame count and flags.
    fn process(
        &self,
        from: *const f32,
        to: *mut f32,
        frames: u32,
        flags: APO_BUFFER_FLAGS,
    ) -> (u32, APO_BUFFER_FLAGS) {
        let input = APO_CONNECTION_PROPERTY {
            pBuffer: from as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: flags,
            u32Signature: u32::from_be_bytes(*b"ACPS"),
        };
        let mut output = APO_CONNECTION_PROPERTY {
            pBuffer: to as usize,
            u32ValidFrameCount: 12_345,
            ..input
        };
        let mut to = &raw mut output;
        unsafe {
            let vtable = Interface::vtable(&self.realtime);
            (vtable.APOProcess)(self.realtime.as_raw(), 1, &(&raw const input), 1, &mut to);
        }
        (output.u32ValidFrameCount, output.u32BufferFlags)
    }
}

/// A stand-in for the audio engine's format object.
#[repr(C)]
struct Media {
    vtable: &'static IAudioMediaType_Vtbl,
    references: AtomicU32,
    format: UNCOMPRESSEDAUDIOFORMAT,
    compressed: bool,
}

static LIVE_MEDIA: AtomicU32 = AtomicU32::new(0);

static MEDIA: IAudioMediaType_Vtbl = {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        unsafe {
            if *iid != IUnknown::IID && *iid != IAudioMediaType::IID {
                *out = std::ptr::null_mut();
                return E_NOINTERFACE;
            }
            add(this);
            *out = this;
            S_OK
        }
    }
    unsafe extern "system" fn add(this: *mut c_void) -> u32 {
        unsafe {
            (*this.cast::<Media>())
                .references
                .fetch_add(1, Ordering::SeqCst)
                + 1
        }
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        unsafe {
            let left = (*this.cast::<Media>())
                .references
                .fetch_sub(1, Ordering::SeqCst)
                - 1;
            if left == 0 {
                drop(Box::from_raw(this.cast::<Media>()));
                LIVE_MEDIA.fetch_sub(1, Ordering::SeqCst);
            }
            left
        }
    }
    unsafe extern "system" fn compressed(this: *mut c_void, out: *mut BOOL) -> HRESULT {
        unsafe { *out = (*this.cast::<Media>()).compressed.into() };
        S_OK
    }
    unsafe extern "system" fn equal(_: *mut c_void, _: *mut c_void, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn wave(_: *mut c_void) -> *mut WAVEFORMATEX {
        std::ptr::null_mut()
    }
    unsafe extern "system" fn uncompressed(
        this: *mut c_void,
        out: *mut UNCOMPRESSEDAUDIOFORMAT,
    ) -> HRESULT {
        unsafe { *out = (*this.cast::<Media>()).format };
        S_OK
    }
    IAudioMediaType_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: add,
            Release: release,
        },
        IsCompressedFormat: compressed,
        IsEqual: equal,
        GetAudioFormat: wave,
        GetUncompressedAudioFormat: uncompressed,
    }
};

fn make_media(format: UNCOMPRESSEDAUDIOFORMAT, compressed: bool) -> IAudioMediaType {
    LIVE_MEDIA.fetch_add(1, Ordering::SeqCst);
    let media = Box::new(Media {
        vtable: &MEDIA,
        references: AtomicU32::new(1),
        format,
        compressed,
    });
    let _ = media.vtable;
    unsafe { IAudioMediaType::from_raw(Box::into_raw(media).cast()) }
}

fn media(kind: GUID, channels: u32, bits: u32, rate: f32) -> IAudioMediaType {
    let format = UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: kind,
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: bits / 8,
        dwValidBitsPerSample: bits,
        fFramesPerSecond: rate,
        dwChannelMask: 3,
    };
    make_media(format, false)
}

/// Calls the format check directly, to see its exact result.
fn check(
    effect: &Effect,
    opposite: Option<&IAudioMediaType>,
    wanted: Option<&IAudioMediaType>,
) -> (HRESULT, *mut c_void) {
    let raw = |m: Option<&IAudioMediaType>| m.map_or(std::ptr::null_mut(), Interface::as_raw);
    let mut out = std::ptr::dangling_mut::<c_void>();
    let vtable = Interface::vtable(&effect.object);
    let mut results = Vec::new();
    for function in [
        vtable.IsInputFormatSupported,
        vtable.IsOutputFormatSupported,
    ] {
        unsafe {
            let result = function(effect.object.as_raw(), raw(opposite), raw(wanted), &mut out);
            if !out.is_null() {
                drop(IAudioMediaType::from_raw(out));
            }
            results.push((result, out));
        }
    }
    assert_eq!(results[0], results[1]);
    results[0]
}

#[test]
fn only_our_class_and_interfaces_exist() {
    let dll = Dll::load();
    assert!(dll.unused());
    let mut out = std::ptr::dangling_mut::<c_void>();
    unsafe {
        let get = dll.class_object;
        assert_eq!(
            get(&FLOAT, &IClassFactory::IID, &mut out),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(out.is_null());
        assert_eq!(get(&CLSID, &FLOAT, &mut out), E_NOINTERFACE);
        assert_eq!(get(std::ptr::null(), &IUnknown::IID, &mut out), E_POINTER);
        assert_eq!(get(&CLSID, &IUnknown::IID, std::ptr::null_mut()), E_POINTER);
        assert!(dll.unused(), "failed calls keep nothing");

        let factory = dll.factory();
        assert!(!dll.unused());
        assert!(factory.CreateInstance::<_, IClassFactory>(None).is_err());
        factory.LockServer(true).unwrap();
        drop(factory);
        assert!(!dll.unused());
        dll.factory().LockServer(false).unwrap();
        assert!(dll.unused());
    }
}

#[test]
fn every_interface_leads_to_every_other() {
    let dll = Dll::load();
    let effect = dll.effect();
    let first: IUnknown = effect.object.cast().unwrap();
    let all: [IUnknown; 5] = [
        effect.object.cast().unwrap(),
        effect.realtime.cast().unwrap(),
        effect.configuration.cast().unwrap(),
        effect
            .object
            .cast::<IAudioSystemEffects>()
            .unwrap()
            .cast()
            .unwrap(),
        effect
            .realtime
            .cast::<IAudioSystemEffects2>()
            .unwrap()
            .cast()
            .unwrap(),
    ];
    assert!(
        all.iter().all(|one| one.as_raw() == first.as_raw()),
        "one identity"
    );
    assert!(effect.object.cast::<IClassFactory>().is_err());
    drop((all, first));
    assert!(!dll.unused());
    drop(effect);
    assert!(dll.unused(), "the last release frees it");
}

/// Owns an effect the way the audio engine may.
#[repr(C)]
struct Owner {
    vtable: &'static IUnknown_Vtbl,
    references: AtomicU32,
    inner: *mut c_void,
}

static OWNER: IUnknown_Vtbl = {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        unsafe {
            if *iid == IUnknown::IID {
                add(this);
                *out = this;
                return S_OK;
            }
            let inner = (*this.cast::<Owner>()).inner;
            let vtable = *inner.cast::<*const IUnknown_Vtbl>();
            ((*vtable).QueryInterface)(inner, iid, out)
        }
    }
    unsafe extern "system" fn add(this: *mut c_void) -> u32 {
        unsafe {
            (*this.cast::<Owner>())
                .references
                .fetch_add(1, Ordering::SeqCst)
                + 1
        }
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        unsafe {
            (*this.cast::<Owner>())
                .references
                .fetch_sub(1, Ordering::SeqCst)
                - 1
        }
    }
    IUnknown_Vtbl {
        QueryInterface: query,
        AddRef: add,
        Release: release,
    }
};

#[test]
fn it_can_be_owned_by_another_object() {
    let dll = Dll::load();
    let mut owner = Owner {
        vtable: &OWNER,
        references: AtomicU32::new(1),
        inner: std::ptr::null_mut(),
    };
    let _ = owner.vtable;
    let factory = dll.factory();
    let create = Interface::vtable(&factory).CreateInstance;
    let this = (&raw mut owner).cast::<c_void>();
    let mut inner = std::ptr::null_mut();
    unsafe {
        let wrong = create(
            factory.as_raw(),
            this,
            &IAudioProcessingObject::IID,
            &mut inner,
        );
        assert_eq!(
            wrong, CLASS_E_NOAGGREGATION,
            "the owner must ask for IUnknown"
        );
        assert!(inner.is_null());
        create(factory.as_raw(), this, &IUnknown::IID, &mut inner).unwrap();
        (*this.cast::<Owner>()).inner = inner;
        assert_ne!(inner, this);

        let outer = IUnknown::from_raw_borrowed(&this).unwrap();
        let object: IAudioProcessingObject = outer.cast().unwrap();
        let count = || (*this.cast::<Owner>()).references.load(Ordering::SeqCst);
        assert_eq!(count(), 2, "references are the owner's");
        let realtime: IAudioProcessingObjectRT = object.cast().unwrap();
        assert_eq!(
            realtime.cast::<IUnknown>().unwrap().as_raw(),
            this,
            "so is the identity"
        );
        assert_eq!(count(), 3);
        drop((object, realtime));
        assert_eq!(count(), 1);
        drop(IUnknown::from_raw(inner));
    }
    drop(factory);
    assert!(dll.unused());
}

#[test]
fn only_float_audio_that_matches_is_taken() {
    let dll = Dll::load();
    let effect = dll.effect();
    let stereo = media(FLOAT, 2, 32, 192_000.0);
    let same = media(FLOAT, 2, 32, 192_000.0);
    assert_eq!(check(&effect, None, Some(&stereo)), (S_OK, stereo.as_raw()));
    assert_eq!(
        check(&effect, Some(&same), Some(&stereo)),
        (S_OK, stereo.as_raw())
    );
    assert_eq!(check(&effect, None, None).0, E_POINTER);
    for (channels, rate) in [(1, 8_000.0), (2, 44_100.0), (6, 48_000.0), (8, 768_000.0)] {
        let media = media(FLOAT, channels, 32, rate);
        assert_eq!(check(&effect, None, Some(&media)).0, S_OK);
        // It cannot change the rate or the channels, but offers what would do.
        assert_eq!(
            check(&effect, Some(&stereo), Some(&media)),
            (S_FALSE, stereo.as_raw())
        );
    }
    let bad = [
        media(PCM, 2, 16, 48_000.0),
        media(PCM, 2, 32, 48_000.0),
        media(FLOAT, 2, 64, 48_000.0),
        media(FLOAT, 0, 32, 48_000.0),
        media(FLOAT, u32::MAX, 32, 48_000.0),
        media(FLOAT, 2, 32, 0.0),
        media(FLOAT, 2, 32, f32::NAN),
        media(FLOAT, 2, 32, f32::INFINITY),
        make_media(
            UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: FLOAT,
                ..Default::default()
            },
            true,
        ),
    ];
    for media in &bad {
        assert_eq!(
            check(&effect, None, Some(media)),
            (APOERR_FORMAT_NOT_SUPPORTED, std::ptr::null_mut())
        );
        assert_eq!(
            check(&effect, Some(&stereo), Some(media)),
            (S_FALSE, stereo.as_raw())
        );
        assert_eq!(
            check(&effect, Some(media), Some(media)).0,
            APOERR_FORMAT_NOT_SUPPORTED
        );
    }
    drop((bad, stereo, same));
    assert_eq!(
        LIVE_MEDIA.load(Ordering::SeqCst),
        0,
        "no format is kept or freed twice"
    );
}

#[test]
fn calls_out_of_order_fail_cleanly() {
    let dll = Dll::load();
    let effect = dll.effect();
    let good = media(FLOAT, 2, 32, 48_000.0);
    let other = media(FLOAT, 2, 32, 44_100.0);
    let bad = media(PCM, 2, 16, 48_000.0);
    unsafe {
        assert_eq!(
            effect.lock(&good, &good, [480, 480]),
            APOERR_NOT_INITIALIZED
        );
        effect.object.Initialize(&[1, 2, 3]).unwrap();
        assert_eq!(
            effect.object.Initialize(&[]).unwrap_err().code(),
            APOERR_ALREADY_INITIALIZED
        );
        assert_eq!(
            effect.configuration.UnlockForProcess().unwrap_err().code(),
            APOERR_ALREADY_UNLOCKED
        );
        assert_eq!(
            effect.lock(&bad, &bad, [480, 480]),
            APOERR_FORMAT_NOT_SUPPORTED
        );
        assert_eq!(
            effect.lock(&good, &other, [480, 480]),
            APOERR_INVALID_CONNECTION_FORMAT
        );
        assert_eq!(
            effect.lock(&good, &good, [480, 479]),
            APOERR_INVALID_OUTPUT_MAXFRAMECOUNT
        );
        let lock = Interface::vtable(&effect.configuration).LockForProcess;
        let this = effect.configuration.as_raw();
        let none = std::ptr::null();
        assert_eq!(lock(this, 2, none, 1, none), APOERR_NUM_CONNECTIONS_INVALID);
        assert_eq!(lock(this, 1, none, 1, none), E_POINTER);
        assert_eq!(lock(this, 1, &none.cast(), 1, &none.cast()), E_POINTER);

        // Not locked: whatever comes in, nothing is written.
        let mut buffer = [1.0_f32; 4];
        let result = effect.process(buffer.as_ptr(), buffer.as_mut_ptr(), 2, BUFFER_VALID);
        assert_eq!(result, (0, BUFFER_INVALID));
        for _ in 0..3 {
            effect.lock(&good, &good, [480, 480]).unwrap();
            assert_eq!(effect.lock(&good, &good, [480, 480]), APOERR_APO_LOCKED);
            effect.object.Reset().unwrap();
            effect.configuration.UnlockForProcess().unwrap();
        }
    }
}

#[test]
fn it_describes_itself() {
    let dll = Dll::load();
    let effect = dll.effect();
    unsafe {
        assert_eq!(effect.object.GetLatency().unwrap(), 0);
        let raw = effect.object.GetRegistrationProperties().unwrap();
        let ours = &*raw;
        assert_eq!(
            (ours.clsid, ours.Flags.0, ours.u32MaxInstances),
            (CLSID, 15, u32::MAX)
        );
        assert_eq!(ours.iidAPOInterfaceList[0], IAudioProcessingObject::IID);
        let name = String::from_utf16_lossy(&ours.szFriendlyName);
        assert_eq!(name.trim_end_matches('\0'), "Suzu EQ");
        CoTaskMemFree(Some(raw.cast()));
        let effects: IAudioSystemEffects2 = effect.object.cast().unwrap();
        let (mut list, mut count) = (std::ptr::dangling_mut(), 9);
        effects
            .GetEffectsList(&mut list, &mut count, HANDLE::default())
            .unwrap();
        assert!(list.is_null() && count == 0);
        assert_eq!(effect.realtime.CalcInputFrames(441), 441);
        assert_eq!(effect.realtime.CalcOutputFrames(441), 441);
    }
}

fn random(seed: &mut u64) -> u32 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (*seed >> 32) as u32
}

/// Every bit pattern there is, also NaN, infinity and denormals.
fn noise(len: usize, seed: &mut u64) -> Vec<f32> {
    (0..len).map(|_| f32::from_bits(random(seed))).collect()
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|s| s.to_bits()).collect()
}

#[test]
fn sound_passes_through_bit_for_bit() {
    let dll = Dll::load();
    let mut seed = 1;
    for channels in [1, 2, 6, 8] {
        let effect = Effect::ready(&dll, channels, 480);
        assert_eq!(
            unsafe { effect.object.GetInputChannelCount() }.unwrap(),
            channels
        );
        for frames in [0, 1, 7, 479, 480] {
            let samples = (frames * channels) as usize;
            let from = noise(samples, &mut seed);
            let marks = noise(16, &mut seed);
            // Separate buffers, with marks behind the end.
            let mut to = [vec![0.5; samples], marks.clone()].concat();
            let result = effect.process(from.as_ptr(), to.as_mut_ptr(), frames, BUFFER_VALID);
            assert_eq!(result, (frames, BUFFER_VALID));
            assert_eq!(bits(&to), bits(&[from.clone(), marks.clone()].concat()));
            // The same buffer.
            let mut both = [from.clone(), marks.clone()].concat();
            let result = effect.process(both.as_ptr(), both.as_mut_ptr(), frames, BUFFER_VALID);
            assert_eq!(result, (frames, BUFFER_VALID));
            assert_eq!(bits(&both), bits(&to));
            // Marked silent: what the buffers hold must not be heard.
            let result = effect.process(from.as_ptr(), to.as_mut_ptr(), frames, BUFFER_SILENT);
            assert_eq!(result, (frames, BUFFER_SILENT));
            assert!(to[..samples].iter().all(|s| s.to_bits() == 0));
            assert_eq!(bits(&to[samples..]), bits(&marks));
        }
        // More than was agreed on: refused, not written past the end.
        let mut to = vec![0.25; 481 * channels as usize];
        let from = noise(to.len(), &mut seed);
        let result = effect.process(from.as_ptr(), to.as_mut_ptr(), 481, BUFFER_VALID);
        assert_eq!(result, (0, BUFFER_INVALID));
        assert!(to.iter().all(|&s| s == 0.25));
        let null = std::ptr::null_mut();
        assert_eq!(
            effect.process(null, null, 480, BUFFER_VALID).1,
            BUFFER_INVALID
        );
        unsafe {
            let process = Interface::vtable(&effect.realtime).APOProcess;
            process(
                effect.realtime.as_raw(),
                0,
                std::ptr::null(),
                0,
                null.cast(),
            );
            process(
                effect.realtime.as_raw(),
                1,
                std::ptr::null(),
                1,
                null.cast(),
            );
        }
    }
}

#[test]
fn an_hour_of_sound() {
    let dll = Dll::load();
    let effect = Effect::ready(&dll, 2, 1_920);
    let mut seed = 3;
    let from = noise(3_840, &mut seed);
    let wanted = bits(&from);
    let mut to = vec![0.0; 3_840];
    let start = Instant::now();
    let mut worst = 0.0_f64;
    // 10 ms blocks at 192 kHz, the Dawn Pro's rate.
    for block in 0..360_000 {
        let before = Instant::now();
        let result = effect.process(from.as_ptr(), to.as_mut_ptr(), 1_920, BUFFER_VALID);
        worst = worst.max(before.elapsed().as_secs_f64());
        assert_eq!(result, (1_920, BUFFER_VALID));
        if block % 5_000 == 0 {
            assert_eq!(bits(&to), wanted);
            to.fill(0.0);
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "an hour took {seconds:.2} s, {:.4}% of one core; slowest block {:.3} ms of 10",
        seconds / 36.0,
        worst * 1000.0
    );
}

#[test]
fn many_effects_on_many_threads() {
    let dll = Dll::load();
    std::thread::scope(|scope| {
        for thread in 0..8 {
            let dll = &dll;
            scope.spawn(move || {
                let mut seed = thread;
                for _ in 0..2_000 {
                    let effect = Effect::ready(dll, 2, 480);
                    let from = noise(64, &mut seed);
                    let mut to = vec![0.0; 64];
                    effect.process(from.as_ptr(), to.as_mut_ptr(), 32, BUFFER_VALID);
                    assert_eq!(bits(&to), bits(&from));
                    unsafe { effect.configuration.UnlockForProcess() }.unwrap();
                }
            });
        }
    });
    assert!(dll.unused());
    assert_eq!(LIVE_MEDIA.load(Ordering::SeqCst), 0);
}

#[test]
fn it_needs_no_separate_runtime() {
    let bytes = std::fs::read(dll_path()).unwrap().to_ascii_lowercase();
    println!("{} KB", bytes.len() / 1024);
    for name in ["vcruntime", "msvcp1", "ucrtbase", "api-ms-win-crt"] {
        let found = bytes.windows(name.len()).any(|w| w == name.as_bytes());
        assert!(!found, "the DLL needs {name}");
    }
}
