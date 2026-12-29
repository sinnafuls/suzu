//! The EQ in the engine, driven as Windows' audio engine would. This links the
//! engine's code instead of loading the DLL, to give it a folder of its own:
//! `%ProgramData%\Suzu` is not touched, nothing is registered or played.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f64::consts::PI;
use std::ffi::c_void;
use std::fs;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use common::*;
use suzu_apo::{CLSID_SUZU, DllCanUnloadNow, DllGetClassObject};
use suzu_core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::PKEY_AudioEndpoint_GUID;
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, IPropertyStore_Vtbl};
use windows::core::*;

const GUID_TEXT: &str = "{40566B93-91E8-4EED-A9A0-80BBD1E9528A}";
/// As the app writes it, in lower case.
const DEVICE: &str = "{0.0.0.00000000}.{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";

const PRESETS: [&str; 3] = [
    include_str!("../../suzu-core/tests/presets/kiwi-ears-ke4.txt"),
    include_str!("../../suzu-core/tests/presets/tangzu-waner-2.txt"),
    include_str!("../../suzu-core/tests/presets/tangzu-waner-sg.txt"),
];

// Counts what the audio call allocates and frees.

struct Counting;

thread_local! {
    static WATCHED: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u32> = const { Cell::new(0) };
}

fn count() {
    if WATCHED.get() {
        COUNT.set(COUNT.get() + 1);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// A property store that knows which output it is about.

#[repr(C)]
struct Store {
    vtable: &'static IPropertyStore_Vtbl,
    guid: &'static str,
}

static STORE: IPropertyStore_Vtbl = {
    unsafe extern "system" fn query(
        _: *mut c_void,
        _: *const GUID,
        _: *mut *mut c_void,
    ) -> HRESULT {
        E_NOINTERFACE
    }
    unsafe extern "system" fn references(_: *mut c_void) -> u32 {
        1
    }
    unsafe extern "system" fn get_count(_: *mut c_void, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn get_at(_: *mut c_void, _: u32, _: *mut PROPERTYKEY) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn get(
        this: *mut c_void,
        key: *const PROPERTYKEY,
        value: *mut PROPVARIANT,
    ) -> HRESULT {
        unsafe {
            assert_eq!(*key, PKEY_AudioEndpoint_GUID);
            value.write(PROPVARIANT::from((*this.cast::<Store>()).guid));
        }
        S_OK
    }
    unsafe extern "system" fn set(
        _: *mut c_void,
        _: *const PROPERTYKEY,
        _: *const PROPVARIANT,
    ) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn commit(_: *mut c_void) -> HRESULT {
        E_NOTIMPL
    }
    IPropertyStore_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: references,
            Release: references,
        },
        GetCount: get_count,
        GetAt: get_at,
        GetValue: get,
        SetValue: set,
        Commit: commit,
    }
};

/// The engine's folder. One test at a time has it.
struct Folder {
    path: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

impl Folder {
    fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::env::temp_dir().join(format!("suzu-eq-{}", std::process::id()));
        suzu_apo::use_folder(path.clone());
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path, _turn: turn }
    }

    fn live(&self) -> PathBuf {
        self.path.join("active.toml")
    }

    /// As the app does: whole, then renamed into place.
    fn write(&self, text: impl AsRef<[u8]>) {
        write(&self.path, text.as_ref());
    }

    fn play(&self, eq: &Eq) {
        self.write(live_text(eq));
    }

    /// The engine may write its status when `active.toml` goes, which is while
    /// the folder is being emptied. Then it takes another try.
    fn remove(&self) {
        let start = Instant::now();
        while let Err(error) = fs::remove_dir_all(&self.path) {
            assert!(
                error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                    && start.elapsed() < Duration::from_secs(5),
                "{error}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn status(&self) -> Option<EngineStatus> {
        let name = format!("status-{}.toml", GUID_TEXT.to_lowercase());
        toml::from_str(&fs::read_to_string(self.path.join(name)).ok()?).ok()
    }

    fn wait_for(&self, what: &str, done: impl Fn(&EngineStatus) -> bool) -> EngineStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.status().filter(&done) {
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write(folder: &Path, bytes: &[u8]) {
    let temp = folder.join("active.toml.tmp");
    fs::write(&temp, bytes).unwrap();
    fs::rename(&temp, folder.join("active.toml")).unwrap();
}

fn live_text(eq: &Eq) -> String {
    let device = |id: &str, bands: &[Band], preamp_db| DeviceEq {
        device: id.into(),
        bands: bands.to_vec(),
        preamp_db,
    };
    let other = "{0.0.0.00000000}.{11111111-91e8-4eed-a9a0-80bbd1e9528a}";
    write_live(&[
        device(other, &[band(100.0, 24.0)], 24.0),
        device(DEVICE, &eq.bands, eq.preamp_db(48_000.0).unwrap()),
    ])
    .unwrap()
}

fn band(freq_hz: f64, gain_db: f64) -> Band {
    Band {
        enabled: true,
        kind: BandKind::Peak,
        freq_hz,
        gain_db,
        q: 1.0,
    }
}

fn eq(preamp_db: f64, bands: &[Band]) -> Eq {
    Eq {
        preamp: Preamp::Manual(preamp_db),
        bands: bands.to_vec(),
    }
}

/// An effect in use, whose sound this thread plays.
struct Playing {
    effect: Effect,
    channels: u32,
}

impl Playing {
    fn start(rate: f64, channels: u32) -> Self {
        Self::on(GUID_TEXT, rate, channels)
    }

    fn on(guid: &'static str, rate: f64, channels: u32) -> Self {
        let effect = unsafe {
            let mut raw = std::ptr::null_mut();
            DllGetClassObject(&CLSID_SUZU, &IClassFactory::IID, &mut raw).unwrap();
            Effect::new(&IClassFactory::from_raw(raw))
        };
        let store = Store {
            vtable: &STORE,
            guid,
        };
        let _ = store.vtable;
        let size = size_of::<APOInitSystemEffects2>();
        let mut init = APOInitSystemEffects2 {
            APOInit: APOInitBaseStruct {
                cbSize: size as u32,
                clsid: CLSID_SUZU,
            },
            ..Default::default()
        };
        unsafe {
            let store = IPropertyStore::from_raw((&raw const store).cast_mut().cast());
            init.pAPOEndpointProperties = ManuallyDrop::new(Some(store));
            let bytes = std::slice::from_raw_parts((&raw const init).cast::<u8>(), size);
            effect.object.Initialize(bytes).unwrap();
        }
        let playing = Self { effect, channels };
        playing.lock(rate);
        playing
    }

    fn lock(&self, rate: f64) {
        let media = media(FLOAT, self.channels, 32, rate as f32);
        let most = (rate / 10.0) as u32;
        self.effect.lock(&media, &media, [most, most]).unwrap();
    }

    fn unlock(&self) {
        unsafe { self.effect.configuration.UnlockForProcess() }.unwrap();
    }

    /// In place. The allocator watches every call that a test makes.
    fn play(&self, samples: &mut [f32], flags: APO_BUFFER_FLAGS) -> APO_BUFFER_FLAGS {
        let frames = samples.len() as u32 / self.channels;
        let buffer = samples.as_mut_ptr();
        WATCHED.set(true);
        let result = self.effect.process(buffer, buffer, frames, flags);
        WATCHED.set(false);
        assert_eq!(COUNT.get(), 0, "the audio call allocated or freed");
        assert_eq!(result.0, frames);
        result.1
    }

    /// Plays in blocks of 10 ms, without waiting in between.
    fn play_all(&self, samples: &mut [f32], rate: f64) {
        let block = (rate / 100.0) as usize * self.channels as usize;
        for block in samples.chunks_mut(block) {
            assert_eq!(self.play(block, BUFFER_VALID), BUFFER_VALID);
        }
    }
}

/// Plays a tone for as long as sound would take, and returns what came out.
fn play_live(playing: &Playing, freq: f64, seconds: f64, mut each: impl FnMut(usize)) -> Vec<f32> {
    let block = 480;
    let mut out = Vec::new();
    let start = Instant::now();
    for index in 0..(seconds * 100.0) as usize {
        each(index);
        let mut samples: Vec<f32> = (0..block)
            .map(|n| tone(freq, index * block + n, 48_000.0))
            .collect();
        playing.play(&mut samples, BUFFER_VALID);
        out.extend(samples);
        let due = Duration::from_millis(10 * (index as u64 + 1));
        std::thread::sleep(due.saturating_sub(start.elapsed()));
    }
    out
}

fn tone(freq: f64, n: usize, rate: f64) -> f32 {
    (0.25 * (2.0 * PI * freq * n as f64 / rate).sin()) as f32
}

/// Largest third difference: tiny for a low tone, large at any click.
fn roughness(signal: &[f32]) -> f64 {
    let third = |w: &[f32]| {
        let [a, b, c, d] = [w[0], w[1], w[2], w[3]].map(f64::from);
        (d - 3.0 * c + 3.0 * b - a).abs()
    };
    signal.windows(4).map(third).fold(0.0, f64::max)
}

fn peak(signal: &[f32]) -> f32 {
    signal.iter().fold(0.0, |most, s| most.max(s.abs()))
}

fn level_db(signal: &[f32], freq: f64, rate: f64) -> f64 {
    let turn = 2.0 * PI * freq / rate;
    let (mut re, mut im) = (0.0, 0.0);
    for (n, sample) in signal.iter().enumerate() {
        let (sin, cos) = (turn * n as f64).sin_cos();
        re += f64::from(*sample) * cos;
        im += f64::from(*sample) * sin;
    }
    10.0 * (re * re + im * im).log10()
}

/// Ends the other threads of a test, also when it fails.
struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `Playing::play` relies on this.
#[test]
fn the_allocation_guard_sees_allocations() {
    WATCHED.set(true);
    drop(std::hint::black_box(vec![1_u8]));
    WATCHED.set(false);
    drop(std::hint::black_box(vec![1_u8]));
    assert_eq!(COUNT.get(), 2, "one allocated and one freed");
}

#[test]
fn the_sound_follows_the_drawn_curve() {
    let folder = Folder::new();
    let mut worst = 0.0_f64;
    for preset in PRESETS {
        let eq = import(preset).into_eq();
        folder.play(&eq);
        let preamp = eq.preamp_db(48_000.0).unwrap();
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let playing = Playing::start(rate, 3);
            // The response to one click holds every frequency.
            let mut samples = vec![0.0; rate as usize * 3];
            samples[..3].fill(0.5);
            playing.play_all(&mut samples, rate);
            let channel = |c: usize| -> Vec<f32> {
                samples.iter().skip(c).step_by(3).map(|s| s * 2.0).collect()
            };
            let (left, right, other) = (channel(0), channel(1), channel(2));
            assert_eq!(left, right);
            assert!((f64::from(other[0]) - 10f64.powf(preamp / 20.0)).abs() < 1e-6);
            assert_eq!(peak(&other[1..]), 0.0, "only the preamp");
            for point in response(&eq.bands, rate).unwrap().iter().step_by(12) {
                let heard = level_db(&left, point.freq_hz, rate);
                worst = worst.max((heard - point.gain_db - preamp).abs());
            }
        }
    }
    println!("furthest from the curve: {worst:.6} dB");
    assert!(worst < 0.1, "{worst} dB");
}

/// The null test: what is left after taking away `suzu-core`'s own output.
#[test]
fn the_sound_is_what_the_core_calculates() {
    let folder = Folder::new();
    let mut seed = 5;
    for preset in PRESETS {
        let eq = import(preset).into_eq();
        folder.play(&eq);
        let eq = Eq {
            preamp: Preamp::Manual(eq.preamp_db(48_000.0).unwrap()),
            ..eq
        };
        let input: Vec<f32> = (0..192_000)
            .map(|_| (random(&mut seed) as f32 / u32::MAX as f32 - 0.5) * 1.8)
            .collect();
        let mut ours = input.clone();
        Playing::start(192_000.0, 2).play_all(&mut ours, 192_000.0);
        let mut wanted = input.clone();
        Processor::new(Chain::design(&eq, 192_000.0).unwrap()).process(&mut wanted, 2);
        wanted.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        assert_eq!(ours, wanted, "nothing is left");
        assert_ne!(ours, input);
    }
}

#[test]
fn dragging_a_band_does_not_click() {
    let folder = Folder::new();
    folder.play(&eq(-12.0, &[band(200.0, 0.0)]));
    let playing = Playing::start(48_000.0, 1);
    let done = AtomicBool::new(false);
    let path = folder.path.clone();
    let (out, writes) = std::thread::scope(|scope| {
        let done = &done;
        // As the app: at most 20 times a second.
        let writer = scope.spawn(move || {
            let mut writes = 0;
            while !done.load(Ordering::Relaxed) {
                writes += 1;
                let turn = f64::from(writes) / 5.0;
                let moved = band(200.0 + 150.0 * turn.sin(), 12.0 * (turn * 1.7).sin());
                write(&path, live_text(&eq(-12.0, &[moved])).as_bytes());
                std::thread::sleep(Duration::from_millis(50));
            }
            writes
        });
        let out = {
            let _done = Done(done);
            play_live(&playing, 200.0, 4.0, |_| {})
        };
        (out, writer.join().unwrap())
    });
    let clean: Vec<f32> = (0..48_000).map(|n| tone(200.0, n, 48_000.0)).collect();
    let mut levels: Vec<f32> = out.chunks(2_400).map(peak).collect();
    levels.sort_by(f32::total_cmp);
    levels.dedup();
    println!(
        "{writes} writes, {} levels heard, roughness {:.6} against {:.6} for the tone alone",
        levels.len(),
        roughness(&out),
        roughness(&clean)
    );
    assert!(levels.len() > 30, "the changes were heard");
    assert!(roughness(&out) < roughness(&clean) * 10.0);
}

/// Everything a broken disk, editor or program could leave there.
#[test]
fn junk_in_the_live_file_is_harmless() {
    let folder = Folder::new();
    let good = live_text(&eq(-6.0, &[band(1_000.0, 6.0)]));
    let edit = |from: &str, to: &str| {
        assert!(good.contains(from), "{from} is not in {good}");
        good.replace(from, to).into_bytes()
    };
    let too_many = DeviceEq {
        device: DEVICE.into(),
        bands: vec![band(1_000.0, 1.0); 21],
        preamp_db: 0.0,
    };
    let too_many = write_live(&[too_many]).unwrap();
    let mut seed = 9;
    let junk: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"\0\0\0\0".to_vec(),
        (0..5_000).map(|_| random(&mut seed) as u8).collect(),
        good.as_bytes()[..good.len() / 2].to_vec(),
        edit("version = 1", "version = 2"),
        edit("-6.0", "nan"),
        edit("-6.0", "inf"),
        edit("-6.0", "9e99"),
        edit("1000.0", "-1000.0"),
        edit("q = 1.0", "q = 0.0"),
        edit("peak", "square"),
        vec![b'['; 60_000],
        vec![b'#'; 200_000],
        too_many.into_bytes(),
    ];
    folder.write(&good);
    let playing = Playing::start(48_000.0, 1);
    let good_status = folder.wait_for("started", |s| s.running && s.error.is_none());
    assert_eq!(
        (good_status.sample_rate, good_status.channels),
        (48_000.0, 1)
    );
    let mut pieces = junk.iter();
    // One after the other during one tone, faster than the engine gives up.
    let out = play_live(&playing, 200.0, 3.0, |index| {
        if index % 15 == 10
            && let Some(bytes) = pieces.next()
        {
            folder.write(bytes);
        }
    });
    assert_eq!(pieces.len(), 0);
    assert!(peak(&out) <= 0.2501, "never louder than the input");
    let clean: Vec<f32> = (0..48_000).map(|n| tone(200.0, n, 48_000.0)).collect();
    assert!(roughness(&out) < roughness(&clean) * 10.0, "no click");
    // By now it plays Flat, bit for bit.
    let tail: Vec<f32> = (0..480)
        .map(|n| tone(200.0, 143_520 + n, 48_000.0))
        .collect();
    assert_eq!(out[143_520..], tail);
    let status = folder.wait_for("an error", |s| s.error.is_some());
    println!("status: {status:?}");

    // Each piece by itself, also when the engine starts with it.
    for bytes in &junk {
        folder.write(bytes);
        let other = Playing::start(48_000.0, 1);
        let mut samples = tail.clone();
        other.play(&mut samples, BUFFER_VALID);
        assert_eq!(samples, tail);
    }

    folder.write(&good);
    folder.wait_for("recovered", |s| s.running && s.error.is_none());
    let out = play_live(&playing, 1_000.0, 0.3, |_| {});
    assert!((peak(&out[9_600..]) - 0.25).abs() < 0.001, "+6 and -6 dB");
}

#[test]
fn a_missing_or_blocked_file_means_flat() {
    let folder = Folder::new();
    let good = eq(-20.0, &[]);
    let quiet = |out: &[f32]| peak(&out[out.len() - 480..]) < 0.03;
    folder.play(&good);
    let playing = Playing::start(48_000.0, 1);
    assert!(quiet(&play_live(&playing, 200.0, 0.1, |_| {})));

    // A short gap is not heard at all. On a busy PC this may take longer than
    // the second that the engine waits, so only what played within it counts.
    let gone = Instant::now();
    fs::remove_file(folder.live()).unwrap();
    let mut in_time = 0;
    let out = play_live(&playing, 200.0, 0.5, |index| {
        if gone.elapsed() < Duration::from_secs(1) {
            in_time = index;
        }
    });
    folder.play(&good);
    assert!(peak(&out[..in_time * 480]) < 0.03);
    assert!(quiet(&play_live(&playing, 200.0, 0.3, |_| {})));

    // Deleted for good, then a folder in its place, then the whole folder gone.
    fs::remove_file(folder.live()).unwrap();
    let out = play_live(&playing, 200.0, 2.0, |_| {});
    assert!(!quiet(&out) && roughness(&out) < 0.001);
    let why = folder.wait_for("missing", |s| s.error.is_some()).error;
    assert_eq!(why.unwrap(), "there is no active.toml");
    fs::create_dir(folder.live()).unwrap();
    assert!(!quiet(&play_live(&playing, 200.0, 0.3, |_| {})));
    folder.remove();
    assert!(!quiet(&play_live(&playing, 200.0, 1.2, |_| {})));

    // And back, although the watched folder is a new one.
    fs::create_dir_all(&folder.path).unwrap();
    folder.play(&good);
    assert!(quiet(&play_live(&playing, 200.0, 1.5, |_| {})));
    folder.play(&eq(0.0, &[]));
    assert!(
        !quiet(&play_live(&playing, 200.0, 0.3, |_| {})),
        "at once again"
    );
}

#[test]
fn silence_lets_the_sound_die_away() {
    let folder = Folder::new();
    folder.play(&eq(0.0, &[band(1_000.0, 12.0)]));
    let playing = Playing::start(48_000.0, 2);
    let mut block = vec![0.5; 960];
    playing.play(&mut block, BUFFER_VALID);
    // The buffer of a silent block may hold anything.
    let mut junk = vec![f32::NAN; 960];
    assert_eq!(playing.play(&mut junk, BUFFER_SILENT), BUFFER_VALID);
    assert!(peak(&junk) > 0.001 && junk.iter().all(|s| s.is_finite()));
    let mut blocks = 1;
    loop {
        junk.fill(1.0);
        blocks += 1;
        if playing.play(&mut junk, BUFFER_SILENT) == BUFFER_SILENT {
            break;
        }
        assert!(blocks < 1_000);
    }
    println!("silent after {blocks} blocks of 10 ms");
    assert!(junk.iter().all(|s| s.to_bits() == 0));
}

#[test]
fn absurd_samples_stay_within_full_scale() {
    let folder = Folder::new();
    folder.play(&eq(24.0, &[band(20.0, 24.0), band(5_000.0, 24.0)]));
    let playing = Playing::start(48_000.0, 2);
    let mut seed = 4;
    for _ in 0..200 {
        let mut block = noise(960, &mut seed);
        playing.play(&mut block, BUFFER_VALID);
        assert!(peak(&block) <= 1.0 && block.iter().all(|s| s.is_finite()));
    }
    let mut blocks = 0;
    let mut block = vec![0.0; 960];
    while playing.play(&mut block, BUFFER_SILENT) != BUFFER_SILENT {
        blocks += 1;
        assert!(blocks < 3_000, "it rings for ever");
    }
}

#[test]
fn only_a_known_output_in_the_file_gets_an_eq() {
    let folder = Folder::new();
    folder.play(&eq(-20.0, &[]));
    let start: Vec<f32> = (0..480).map(|n| tone(200.0, n, 48_000.0)).collect();
    for guid in ["{99999999-91E8-4EED-A9A0-80BBD1E9528A}", "", r"..\..\x"] {
        let playing = Playing::on(guid, 48_000.0, 2);
        let mut samples = start.clone();
        playing.play(&mut samples, BUFFER_VALID);
        assert_eq!(samples, start, "{guid}");
    }
    let names = fs::read_dir(&folder.path).unwrap();
    let names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
    assert_eq!(
        names.len(),
        2,
        "one status file beside active.toml: {names:?}"
    );
}

#[test]
fn the_status_file_says_whether_it_runs() {
    let folder = Folder::new();
    folder.play(&Eq::default());
    let first = Playing::start(44_100.0, 2);
    let status = folder.wait_for("first", |s| s.running);
    assert_eq!(status.process, std::process::id());
    assert_eq!((status.sample_rate, status.channels), (44_100.0, 2));
    // Windows may start the next one before it stops the last.
    let second = Playing::start(96_000.0, 2);
    folder.wait_for("second", |s| s.sample_rate == 96_000.0);
    first.unlock();
    assert!(folder.status().unwrap().running);
    // Freed without unlocking.
    drop(second);
    assert!(!folder.status().unwrap().running);
    drop(first);
    assert_eq!(DllCanUnloadNow(), S_OK);
    let left = fs::read_dir(&folder.path).unwrap().count();
    assert_eq!(left, 2, "no temporary files");
}

#[test]
fn starting_and_stopping_during_sound() {
    let folder = Folder::new();
    folder.play(&import(PRESETS[0]).into_eq());
    let playing = Playing::start(48_000.0, 2);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let realtime = playing.effect.realtime.as_raw() as usize;
            let done = &done;
            scope.spawn(move || {
                let vtable =
                    unsafe { &**(realtime as *const *const IAudioProcessingObjectRT_Vtbl) };
                let mut buffer = vec![0.1_f32; 960];
                while !done.load(Ordering::Relaxed) {
                    let input = APO_CONNECTION_PROPERTY {
                        pBuffer: buffer.as_mut_ptr() as usize,
                        u32ValidFrameCount: 480,
                        u32BufferFlags: BUFFER_VALID,
                        u32Signature: 0,
                    };
                    let mut output = input;
                    let mut to = &raw mut output;
                    unsafe {
                        (vtable.APOProcess)(realtime as _, 1, &(&raw const input), 1, &mut to)
                    };
                }
            });
        }
        let _done = Done(&done);
        for rate in [48_000.0, 96_000.0].into_iter().cycle().take(200) {
            playing.unlock();
            playing.lock(rate);
        }
    });
}

/// The heaviest case there is: 20 bands at 192 kHz, always in a fade.
#[test]
fn it_is_fast_enough() {
    let folder = Folder::new();
    let bands: Vec<Band> = (0..20).map(|n| band(30.0 * 1.4_f64.powi(n), 2.0)).collect();
    folder.play(&eq(-24.0, &bands));
    let playing = Playing::start(192_000.0, 2);
    let mut block = vec![0.1; 3_840];
    let time = |blocks: u32, each: &mut dyn FnMut(u32)| {
        let (mut total, mut worst) = (0.0, 0.0_f64);
        let mut block = vec![0.1; 3_840];
        for n in 0..blocks {
            each(n);
            let start = Instant::now();
            playing.play(&mut block, BUFFER_VALID);
            let took = start.elapsed().as_secs_f64();
            total += took;
            worst = worst.max(took);
        }
        (total * 100.0 / f64::from(blocks) * 100.0, worst * 1000.0)
    };
    playing.play(&mut block, BUFFER_VALID);
    let steady = time(1_000, &mut |_| {});
    let changing = time(200, &mut |n| {
        folder.play(&eq(-24.0 + f64::from(n % 2), &bands));
        std::thread::sleep(Duration::from_millis(5));
    });
    for (what, (load, worst)) in [("steady", steady), ("changing", changing)] {
        println!("{what}: {load:.2}% of one core, slowest block {worst:.3} ms of 10");
        assert!(load < 50.0);
    }
}
