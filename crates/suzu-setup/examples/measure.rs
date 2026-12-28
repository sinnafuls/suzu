//! Checks what Windows really sends to an output against the EQ in use there.
//!
//! It plays a quiet sweep, records the output digitally (WASAPI loopback) and
//! compares both with `suzu-core`. The recording stays in memory. No setting
//! is changed.
//!
//! ```text
//! measure <output>            show what would be measured
//! measure <output> --silent   only play digital silence, to test the recording
//! measure <output> --play     play the sweep. Take the IEMs out first!
//! ```

use std::f64::consts::TAU;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use suzu_core::{Chain, Eq, Processor, live_eq, response};
use suzu_setup::install::{link, output_key};
use suzu_setup::{OutputDevice, output_devices};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{GUID, HSTRING};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// -30 dBFS.
const LEVEL: f64 = 0.031_622_776_6;
/// Silence before the sweep. Shows whether anything else is playing.
const QUIET: f64 = 1.5;
const SWEEP: f64 = 12.0;
/// Lets the filters ring out.
const TAIL: f64 = 0.5;
const FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

const MOST_OFF_DB: f64 = 0.1;
const MOST_LEFT_DB: f64 = -80.0;

fn main() -> ExitCode {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut take = |flag: &str| {
        let before = arguments.len();
        arguments.retain(|a| a != flag);
        arguments.len() != before
    };
    let (play, silent) = (take("--play"), take("--silent"));
    let [wanted] = arguments.as_slice() else {
        eprintln!("measure <output> [--silent | --play]");
        return ExitCode::FAILURE;
    };
    match run(wanted, play, silent) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("Stopped: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(wanted: &str, play: bool, silent: bool) -> Result<bool> {
    let devices = output_devices()?;
    let fits = |d: &&OutputDevice| d.connected && (d.id == wanted || d.full_name.contains(wanted));
    let found: Vec<&OutputDevice> = devices.iter().filter(fits).collect();
    let [device] = found.as_slice() else {
        return Err(format!("{} connected outputs match {wanted:?}", found.len()).into());
    };
    let eq = eq_in_use(&device.id)?;
    println!(
        "Output: {}, engine: {:?}",
        device.full_name,
        link(&device.id)
    );
    println!(
        "EQ in use: {} bands, preamp {:.1} dB",
        eq.bands.len(),
        eq.preamp_db(48_000.0)?
    );
    if !play && !silent {
        println!(
            "Nothing was played. With --play: {SWEEP} s from 10 Hz to 22 kHz at -30 dBFS, \
             after {QUIET} s of silence."
        );
        return Ok(true);
    }
    let (played, recorded, format) = stream(&device.id, play)?;
    println!(
        "Recorded {:.2} s at {} Hz, {} channels, without gaps",
        recorded.len() as f64 / format.channels as f64 / format.rate,
        format.rate,
        format.channels
    );
    if !play {
        return Ok(true);
    }
    if eq_in_use(&device.id)? != eq {
        return Err("the EQ was changed during the test".into());
    }
    let mut good = true;
    for channel in 0..format.channels.min(2) {
        let heard: Vec<f32> = recorded
            .iter()
            .skip(channel)
            .step_by(format.channels)
            .copied()
            .collect();
        let report = compare(&played, &heard, &eq, format.rate)?;
        println!("Channel {}: {report}", channel + 1);
        good &= report.passes();
    }
    println!("{}", if good { "PASS" } else { "FAIL" });
    Ok(good)
}

/// From the file the engine reads.
fn eq_in_use(id: &str) -> Result<Eq> {
    let folder = std::env::var_os("ProgramData").ok_or("no ProgramData")?;
    let path = std::path::Path::new(&folder).join("Suzu/active.toml");
    let text = std::fs::read_to_string(path)?;
    Ok(live_eq(&text, output_key(id)?).map_err(|error| format!("active.toml: {error:?}"))?)
}

// The sound

fn silence(rate: f64) -> usize {
    (QUIET * rate) as usize
}

/// One channel: silence, a sweep with the same time for every octave, silence.
fn sweep(rate: f64) -> Vec<f32> {
    let (from, to) = (10.0_f64, 22_000.0_f64.min(rate * 0.46));
    let octaves = (to / from).ln();
    let mut samples = vec![0.0; silence(rate)];
    samples.extend((0..(SWEEP * rate) as usize).map(|i| {
        let t = i as f64 / rate;
        let phase = TAU * from * SWEEP / octaves * ((t / SWEEP * octaves).exp() - 1.0);
        // No click at either end.
        let fade = (t / 0.2).min((SWEEP - t) / 0.02).clamp(0.0, 1.0);
        let fade = 0.5 - 0.5 * (fade * TAU / 2.0).cos();
        (LEVEL * fade * phase.sin()) as f32
    }));
    samples.resize(samples.len() + (TAIL * rate) as usize, 0.0);
    samples
}

// The comparison

struct Report {
    /// Against the calculated sound, in dBFS.
    left_db: f64,
    /// The same, with no EQ at all.
    left_flat_db: f64,
    sound_db: f64,
    /// Furthest from the curve, and where.
    off_db: f64,
    off_hz: f64,
    /// The average distance from the curve. A volume control would be all of it.
    level_db: f64,
}

impl Report {
    fn passes(&self) -> bool {
        self.off_db < MOST_OFF_DB && self.left_db < MOST_LEFT_DB
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "furthest from the curve {:.4} dB at {:.0} Hz (level {:+.4} dB); \
             left after subtracting {:.1} dBFS, sound {:.1} dBFS",
            self.off_db, self.off_hz, self.level_db, self.left_db, self.sound_db
        )?;
        if self.left_flat_db < MOST_LEFT_DB && self.left_db >= MOST_LEFT_DB {
            write!(f, "\n  The recording has no EQ in it")?;
        }
        Ok(())
    }
}

fn compare(played: &[f32], heard: &[f32], eq: &Eq, rate: f64) -> Result<Report> {
    let mut wanted = played.to_vec();
    Processor::new(Chain::design(eq, rate)?).process(&mut wanted, 1);
    let left = |of: &[f32]| -> Result<(usize, f64)> {
        let late = find(of, heard, rate).ok_or("the sweep is not in the recording")?;
        let part = &heard[late..];
        let rest = of.iter().zip(part).map(|(a, b)| f64::from(b - a).powi(2));
        Ok((late, decibels((rest.sum::<f64>() / of.len() as f64).sqrt())))
    };
    let (late, left_db) = left(&wanted)?;
    let left_flat_db = left(played).map_or(0.0, |(_, db)| db);
    let heard = &heard[late..(late + played.len()).min(heard.len())];

    let preamp = eq.preamp_db(rate)?;
    let points = response(&eq.bands, rate)?;
    let points: Vec<_> = points
        .iter()
        .filter(|p| (20.0..=20_000.0).contains(&p.freq_hz))
        .step_by(4)
        .collect();
    // Two threads, as this is most of the work.
    let measure = |points: &[&suzu_core::CurvePoint]| -> Vec<(f64, f64)> {
        let off = |p: &&suzu_core::CurvePoint| {
            let gain = decibels(level(heard, p.freq_hz, rate) / level(played, p.freq_hz, rate));
            (p.freq_hz, gain - p.gain_db - preamp)
        };
        points.iter().map(off).collect()
    };
    let (low, high) = points.split_at(points.len() / 2);
    let off = std::thread::scope(|scope| {
        let low = scope.spawn(|| measure(low));
        let high = measure(high);
        let mut all = low.join().expect("the calculation does not panic");
        all.extend(high);
        all
    });
    let (off_hz, off_db) = off
        .iter()
        .map(|&(hz, db)| (hz, db.abs()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or("no frequencies")?;
    let power = heard.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
    Ok(Report {
        left_db,
        left_flat_db,
        sound_db: decibels((power / heard.len() as f64).sqrt()),
        off_db,
        off_hz,
        level_db: off.iter().map(|(_, db)| db).sum::<f64>() / off.len() as f64,
    })
}

fn decibels(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-12).log10()
}

/// How much of one frequency there is.
fn level(samples: &[f32], freq: f64, rate: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    let (sin, cos) = (TAU * freq / rate).sin_cos();
    let (mut c, mut s) = (1.0_f64, 0.0_f64);
    for sample in samples {
        let sample = f64::from(*sample);
        re += sample * c;
        im += sample * s;
        (c, s) = (c * cos - s * sin, s * cos + c * sin);
    }
    re.hypot(im)
}

/// How many frames later `heard` has `wanted`, up to a second. Looks for a
/// short piece from near the end of the sweep, which is unlike any other.
fn find(wanted: &[f32], heard: &[f32], rate: f64) -> Option<usize> {
    let from = ((QUIET + SWEEP * 0.85) * rate) as usize;
    let piece = &wanted[from..from + 1024];
    let power = |s: &[f32]| s.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
    let last = heard.len().checked_sub(wanted.len())?.min(rate as usize);
    let own = power(piece);
    let (late, fit) = (0..=last)
        .map(|late| {
            let there = &heard[from + late..from + late + piece.len()];
            let both: f32 = piece.iter().zip(there).map(|(a, b)| a * b).sum();
            let size = (own * power(there)).sqrt().max(1e-30);
            (late, f64::from(both) / size)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    (fit > 0.5).then_some(late)
}

// Windows

#[derive(Clone, Copy)]
struct Format {
    rate: f64,
    channels: usize,
}

/// Plays the sweep, or as much silence, and records the output meanwhile.
/// Returns one channel of what was played and all channels of the recording.
fn stream(id: &str, play: bool) -> Result<(Vec<f32>, Vec<f32>, Format)> {
    // SAFETY: COM is started on this thread and stays on until the process
    // ends. Every interface is used on this thread only. `format` points to
    // what `GetMixFormat` allocated and is freed after its last use. The
    // buffers are only used between Get and Release, for the number of frames
    // Windows gave, whose layout is checked to be 32-bit float first.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = all.GetDevice(&HSTRING::from(id))?;
        let output: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let input: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let raw = output.GetMixFormat()?;
        let format = read_format(raw);
        let started = format.as_ref().ok().map(|_| {
            // 0.2 s to play from, 2 s to record into.
            output.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, raw, None)?;
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK;
            input.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_000_000, 0, raw, None)
        });
        CoTaskMemFree(Some(raw.cast()));
        let format = format?;
        started.transpose()?;
        let render: IAudioRenderClient = output.GetService()?;
        let capture: IAudioCaptureClient = input.GetService()?;
        let size = output.GetBufferSize()?;

        let mut sound = sweep(format.rate);
        if !play {
            sound.fill(0.0);
        }
        // More than the sound, as the recording starts before it.
        let needed = (sound.len() + (0.5 * format.rate) as usize) * format.channels;
        let mut recorded: Vec<f32> = Vec::with_capacity(needed * 2);
        let mut next = 0;
        let mut checked = false;
        input.Start()?;
        output.Start()?;
        let begun = Instant::now();
        let result = loop {
            if begun.elapsed().as_secs_f64() > QUIET + SWEEP + TAIL + 5.0 {
                break Err("the output is too slow".into());
            }
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                // The first packets may say so before the sound begins.
                let gap = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                if gap && recorded.len() / format.channels > silence(format.rate) / 2 {
                    return Err("the recording has a gap. Try again".into());
                }
                let count = frames as usize * format.channels;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    recorded.resize(recorded.len() + count, 0.0);
                } else {
                    recorded.extend_from_slice(std::slice::from_raw_parts(data.cast(), count));
                }
                capture.ReleaseBuffer(frames)?;
            }
            if recorded.len() >= needed {
                break Ok(());
            }
            let free = (size - output.GetCurrentPadding()?) as usize;
            let mut frames = free;
            if play && !checked {
                // Holds the sweep back until it is known to be alone.
                let until = silence(format.rate);
                frames = frames.min(until - next);
                if frames == 0 && next == until {
                    let enough = recorded.len() / format.channels >= until / 2;
                    let loudest = recorded.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
                    if !enough {
                        break Err("the recording did not start".into());
                    }
                    if loudest > 1e-5 {
                        break Err("something else is playing. Nothing was played".into());
                    }
                    checked = true;
                    continue;
                }
            }
            if frames > 0 {
                let data = render.GetBuffer(frames as u32)?.cast::<f32>();
                let buffer = std::slice::from_raw_parts_mut(data, frames * format.channels);
                for frame in buffer.chunks_exact_mut(format.channels) {
                    frame.fill(0.0);
                    let sample = sound.get(next).copied().unwrap_or(0.0);
                    frame.iter_mut().take(2).for_each(|s| *s = sample);
                    next += 1;
                }
                render.ReleaseBuffer(frames as u32, 0)?;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        output.Stop()?;
        input.Stop()?;
        result.map(|()| (sound, recorded, format))
    }
}

/// # Safety
/// `raw` must point to a whole format from `GetMixFormat`.
unsafe fn read_format(raw: *const WAVEFORMATEX) -> Result<Format> {
    // SAFETY: the caller promises a whole format. It is only read as the longer
    // kind when it says that it is one. Both are packed, so read unaligned.
    let (format, float) = unsafe {
        let format = raw.read_unaligned();
        let long = format.wFormatTag == 0xFFFE && format.cbSize >= 22;
        let float = long && {
            let long = raw.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
            let kind = long.SubFormat;
            kind == FLOAT
        };
        (format, float || format.wFormatTag == 3)
    };
    if !float || format.wBitsPerSample != 32 || format.nChannels == 0 {
        return Err("Windows does not mix this output in 32-bit float".into());
    }
    Ok(Format {
        rate: f64::from(format.nSamplesPerSec),
        channels: usize::from(format.nChannels),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use suzu_core::{Band, BandKind, Preamp};

    const RATE: f64 = 48_000.0;

    fn eq() -> Eq {
        let band = |kind, freq_hz, gain_db| Band {
            enabled: true,
            kind,
            freq_hz,
            gain_db,
            q: 0.7,
        };
        Eq {
            preamp: Preamp::Manual(-4.2),
            bands: vec![
                band(BandKind::LowShelf, 105.0, 5.7),
                band(BandKind::Peak, 6_379.0, -4.0),
            ],
        }
    }

    /// As a perfect output with this EQ would be recorded, `late` frames later.
    fn heard(eq: &Eq, late: usize) -> Vec<f32> {
        let mut samples = sweep(RATE);
        Processor::new(Chain::design(eq, RATE).unwrap()).process(&mut samples, 1);
        let mut all = vec![0.0; late];
        all.extend(samples);
        all.resize(all.len() + 24_000 - late, 0.0);
        all
    }

    #[test]
    fn a_perfect_recording_passes() {
        for late in [0, 1, 4_801] {
            let report = compare(&sweep(RATE), &heard(&eq(), late), &eq(), RATE).unwrap();
            assert!(report.passes(), "{report}");
            assert!(report.off_db < 0.001 && report.left_db < -200.0, "{report}");
        }
    }

    #[test]
    fn it_notices_what_is_wrong() {
        let played = sweep(RATE);
        // No EQ at all.
        let report = compare(&played, &heard(&Eq::default(), 100), &eq(), RATE).unwrap();
        assert!(!report.passes());
        assert!(report.to_string().contains("no EQ in it"), "{report}");

        // One band is 0.2 dB off.
        let mut wrong = eq();
        wrong.bands[1].gain_db += 0.2;
        let report = compare(&played, &heard(&wrong, 100), &eq(), RATE).unwrap();
        assert!(!report.passes() && report.off_db > 0.15, "{report}");
        assert!((5_000.0..8_000.0).contains(&report.off_hz), "{report}");

        // Half a dB quieter everywhere, as from a volume control.
        let quiet: Vec<f32> = heard(&eq(), 100).iter().map(|s| s * 0.944).collect();
        let report = compare(&played, &quiet, &eq(), RATE).unwrap();
        assert!(
            !report.passes() && (report.level_db + 0.5).abs() < 0.01,
            "{report}"
        );

        // Ten lost frames in the middle.
        let mut gap = heard(&eq(), 100);
        gap.drain(300_000..300_010);
        gap.resize(gap.len() + 10, 0.0);
        assert!(!compare(&played, &gap, &eq(), RATE).unwrap().passes());

        let nothing = vec![0.0; played.len() + 1_000];
        assert!(compare(&played, &nothing, &eq(), RATE).is_err());
    }

    #[test]
    fn the_sweep_is_quiet() {
        for rate in [44_100.0, 192_000.0] {
            let sweep = sweep(rate);
            let loudest = sweep.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
            assert!(loudest <= 0.0317 && loudest > 0.031);
            assert!(sweep[..silence(rate)].iter().all(|s| *s == 0.0));
            let step = sweep.windows(2).map(|w| (w[1] - w[0]).abs());
            assert!(step.fold(0.0, f32::max) < 0.0632, "no jumps");
        }
    }
}
