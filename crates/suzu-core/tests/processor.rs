mod common;

use std::f64::consts::PI;

use common::{Rng, band, profiles, unity};
use suzu_core::{
    BandKind::*, CROSSFADE_SECONDS, Chain, Eq, EqError, Preamp, Processor, RateMismatch,
};

const RATE: f64 = 48_000.0;

fn chain(eq: &Eq) -> Chain {
    Chain::design(eq, RATE).unwrap()
}

fn tone(freq: f64, frames: u32) -> Vec<f32> {
    (0..frames)
        .map(|n| (0.5 * (2.0 * PI * freq * f64::from(n) / RATE).sin()) as f32)
        .collect()
}

/// Largest third difference: tiny for a low tone, large at any click.
fn roughness(signal: &[f32]) -> f64 {
    signal
        .windows(4)
        .map(|w| {
            let [a, b, c, d] = [w[0], w[1], w[2], w[3]].map(f64::from);
            (d - 3.0 * c + 3.0 * b - a).abs()
        })
        .fold(0.0, f64::max)
}

#[test]
fn flat_is_bit_identical() {
    let mut rng = Rng::new(3);
    let input: Vec<f32> = (0..9_600).map(|_| rng.between(-1.0, 1.0) as f32).collect();
    let mut output = input.clone();
    Processor::new(chain(&Eq::default())).process(&mut output, 2);
    assert_eq!(input, output);
}

#[test]
fn only_front_left_and_right_are_equalised() {
    let mut eq = unity(vec![band(Peak, 1_000.0, 12.0, 1.0)]);
    eq.preamp = Preamp::Manual(-6.0);
    let mono = tone(1_000.0, 4_800);
    let mut frames: Vec<f32> = mono.iter().flat_map(|s| [*s; 6]).collect();
    Processor::new(chain(&eq)).process(&mut frames, 6);
    let mut expected = mono.clone();
    Processor::new(chain(&eq)).process(&mut expected, 1);
    let preamp = 10f64.powf(-6.0 / 20.0);
    for ((frame, eq), dry) in frames.as_chunks::<6>().0.iter().zip(&expected).zip(&mono) {
        assert_eq!(frame[..2], [*eq; 2]);
        assert_eq!(frame[2..], [(f64::from(*dry) * preamp) as f32; 4]);
    }
}

#[test]
fn block_size_does_not_matter_even_during_a_fade() {
    let run = |block: usize| {
        let mut signal = tone(300.0, 4_800);
        let mut processor = Processor::new(chain(&Eq::default()));
        processor.set_chain(chain(&profiles()[0].1)).unwrap();
        signal
            .chunks_mut(block)
            .for_each(|b| processor.process(b, 1));
        signal
    };
    assert_eq!(run(4_800), run(1));
    assert_eq!(run(4_800), run(441));
}

/// Drags a band around during a tone, faster than a fade can finish, then
/// switches between whole profiles.
#[test]
fn changes_do_not_click() {
    let mut signal = tone(200.0, 96_000);
    let clean = roughness(&signal);
    let mut processor = Processor::new(chain(&Eq::default()));
    let profiles = profiles();
    for (i, block) in signal.chunks_mut(240).enumerate() {
        let eq = if i < 200 {
            let turn = i as f64 / 200.0;
            unity(vec![band(
                Peak,
                100.0 + 400.0 * turn,
                12.0 * (turn * 40.0).sin(),
                2.0,
            )])
        } else {
            profiles[(i / 20) % profiles.len()].1.clone()
        };
        processor.set_chain(chain(&eq)).unwrap();
        processor.process(block, 1);
    }
    let changed = roughness(&signal);

    // The same measure on a switch with no fade shows that it can see a click.
    let mut hard = tone(200.0, 9_600);
    let loud = unity(vec![band(Peak, 200.0, 12.0, 2.0)]);
    Processor::new(chain(&loud)).process(&mut hard[..5_000], 1);
    let click = roughness(&hard);

    println!("roughness: clean {clean:.6}, while changing {changed:.6}, hard switch {click:.6}");
    assert!(changed < clean * 10.0, "{changed} against {clean}");
    assert!(click > changed * 20.0);
}

#[test]
fn fade_lasts_ten_milliseconds_and_the_last_change_wins() {
    let gain = |db| Eq {
        preamp: Preamp::Manual(db),
        bands: vec![],
    };
    let frames = (CROSSFADE_SECONDS * RATE) as usize;
    let mut processor = Processor::new(chain(&gain(0.0)));
    let mut signal = vec![1.0f32; 3 * frames];
    processor.set_chain(chain(&gain(-6.0))).unwrap();
    processor.set_chain(chain(&gain(-1.0))).unwrap();
    processor.set_chain(chain(&gain(-12.0))).unwrap();
    processor.process(&mut signal, 1);
    let at = |db: f64| 10f64.powf(db / 20.0) as f32;
    assert!(signal[0] < 1.0 && signal[frames - 2] > at(-6.0));
    assert_eq!(signal[frames - 1], at(-6.0));
    assert_eq!(signal[2 * frames - 1], at(-12.0));
    assert_eq!(signal[3 * frames - 1], at(-12.0));
}

#[test]
fn bad_settings_leave_the_last_good_chain_playing() {
    let good = unity(vec![band(Peak, 1_000.0, 6.0, 1.0)]);
    let mut processor = Processor::new(chain(&good));
    let mut bad = good.clone();
    bad.bands[0].q = f64::NAN;
    assert_eq!(Chain::design(&bad, RATE), Err(EqError::Q));
    bad.bands[0].enabled = false;
    assert_eq!(Chain::design(&bad, RATE), Err(EqError::Q));
    let other_rate = Chain::design(&good, 96_000.0).unwrap();
    assert_eq!(processor.set_chain(other_rate), Err(RateMismatch));

    let mut actual = tone(1_000.0, 4_800);
    let mut expected = actual.clone();
    processor.process(&mut actual, 1);
    Processor::new(chain(&good)).process(&mut expected, 1);
    assert_eq!(actual, expected);
}

#[test]
fn bad_samples_do_not_poison_the_filters() {
    let mut processor = Processor::new(chain(&profiles()[1].1));
    let mut signal = tone(1_000.0, 480);
    signal[10] = f32::NAN;
    signal[11] = f32::INFINITY;
    signal[12] = f32::NEG_INFINITY;
    processor.process(&mut signal, 1);
    assert!(signal.iter().all(|s| s.is_finite() && s.abs() < 2.0));
}

#[test]
fn odd_buffers_are_safe() {
    let mut processor = Processor::new(chain(&profiles()[0].1));
    processor.process(&mut [], 2);
    processor.process(&mut [0.5; 3], 0);
    let mut partial = [0.5; 3];
    processor.process(&mut partial, 2);
    assert_eq!(partial[2], 0.5);
}

/// Every corner of the allowed ranges stays stable and dies away.
#[test]
fn extreme_bands_decay_to_silence() {
    for rate in [8_000.0, 44_100.0, 768_000.0] {
        for kind in [Peak, LowShelf, HighShelf] {
            for (freq, gain, q) in [
                (20.0, 24.0, 10.0),
                (20.0, -24.0, 0.1),
                (20_000.0, 24.0, 10.0),
                (20_000.0, -24.0, 0.1),
            ] {
                let eq = unity(vec![band(kind, freq, gain, q)]);
                let mut processor = Processor::new(Chain::design(&eq, rate).unwrap());
                // The slowest corner (20 Hz, +24 dB, Q 10) has a time constant of 0.63 s.
                let mut signal = vec![0.0f32; (rate * 12.0) as usize];
                signal[0] = 1.0;
                processor.process(&mut signal, 1);
                let tail = &signal[signal.len() - 100..];
                assert!(
                    tail.iter().all(|s| s.abs() < 1e-6),
                    "{kind:?} {freq} {gain} {q} at {rate}"
                );
            }
        }
    }
}

/// A band that is switched on again must not play what it held when it was
/// switched off.
#[test]
fn a_band_comes_back_without_its_old_sound() {
    let on = unity(vec![band(Peak, 100.0, 12.0, 5.0)]);
    let mut off = on.clone();
    off.bands[0].enabled = false;
    let mut processor = Processor::new(chain(&on));
    processor.process(&mut tone(100.0, 4_810), 1);
    let mut silence = vec![0.0; 9_600];
    processor.set_chain(chain(&off)).unwrap();
    processor.process(&mut silence, 1);
    assert!(processor.is_flat() && processor.has_died_away());
    let mut silence = vec![0.0; 9_600];
    processor.set_chain(chain(&on)).unwrap();
    processor.process(&mut silence, 1);
    assert!(silence.iter().all(|&s| s == 0.0));
}
