//! M1 check: play a sine sweep through the real processor and compare what
//! comes out with the calculated curve.

mod common;

use std::f64::consts::PI;

use common::{Rng, band, profiles, unity};
use suzu_core::{BandKind::*, Biquad, Chain, Eq, Preamp, Processor};

const LIMIT_DB: f64 = 0.05;

/// A logarithmic sweep from 5 Hz to just under half the sample rate, then
/// silence so the filters can ring out.
fn sweep(rate: f64) -> Vec<f32> {
    let (seconds, low, high) = (3.0, 5.0, 0.499 * rate);
    let ratio = f64::ln(high / low);
    let mut out: Vec<f32> = (0..(seconds * rate) as usize)
        .map(|n| {
            let t = n as f64 / rate;
            let phase = 2.0 * PI * low * seconds / ratio * ((t / seconds * ratio).exp() - 1.0);
            (0.5 * phase.sin()) as f32
        })
        .collect();
    out.resize(out.len() + (2.5 * rate) as usize, 0.0);
    out
}

/// Size of the signal's spectrum at one frequency.
fn spectrum(signal: &[f32], freq: f64, rate: f64) -> f64 {
    let (step_im, step_re) = (-2.0 * PI * freq / rate).sin_cos();
    let (mut re, mut im) = (1.0, 0.0);
    let (mut sum_re, mut sum_im) = (0.0, 0.0);
    for &x in signal {
        sum_re += f64::from(x) * re;
        sum_im += f64::from(x) * im;
        (re, im) = (re * step_re - im * step_im, re * step_im + im * step_re);
    }
    f64::hypot(sum_re, sum_im)
}

fn cases() -> Vec<(&'static str, Eq)> {
    let mut cases = profiles();
    cases.push(("peak +6", unity(vec![band(Peak, 1_000.0, 6.0, 1.41)])));
    cases.push(("low shelf +6", unity(vec![band(LowShelf, 105.0, 6.0, 0.7)])));
    cases.push((
        "high shelf +6",
        unity(vec![band(HighShelf, 10_000.0, 6.0, 0.7)]),
    ));
    cases.push((
        "extremes",
        unity(vec![
            band(Peak, 20.0, 24.0, 10.0),
            band(Peak, 20_000.0, -24.0, 10.0),
            band(LowShelf, 20.0, -24.0, 0.1),
            band(HighShelf, 20_000.0, 24.0, 0.1),
        ]),
    ));
    let mut rng = Rng::new(20);
    let bands = (0..20)
        .map(|_| {
            let mut band = rng.band();
            band.gain_db /= 3.0;
            band
        })
        .collect();
    cases.push((
        "20 random bands",
        Eq {
            preamp: Preamp::Auto,
            bands,
        },
    ));
    cases
}

fn check(rate: f64) {
    let input = sweep(rate);
    let freqs: Vec<f64> = (0..60)
        .map(|i| 20.0 * 1_000f64.powf(f64::from(i) / 59.0))
        .collect();
    let reference: Vec<f64> = freqs.iter().map(|f| spectrum(&input, *f, rate)).collect();

    for (name, eq) in cases() {
        let mut output = input.clone();
        let mut processor = Processor::new(Chain::design(&eq, rate).unwrap());
        for block in output.chunks_mut(479) {
            processor.process(block, 1);
        }
        let filters: Vec<_> = eq
            .bands
            .iter()
            .filter(|b| b.enabled)
            .map(|b| Biquad::design(b, rate).unwrap())
            .collect();
        let preamp = eq.preamp_db(rate).unwrap();
        let mut worst = (0.0, 0.0);
        for (freq, reference) in freqs.iter().zip(&reference) {
            let measured = 20.0 * (spectrum(&output, *freq, rate) / reference).log10();
            let calculated = preamp + filters.iter().map(|b| b.gain_db(*freq, rate)).sum::<f64>();
            let error = (measured - calculated).abs();
            assert!(
                error < LIMIT_DB,
                "{name} at {rate}, {freq:.1} Hz: measured {measured:.4}, calculated {calculated:.4}"
            );
            if error > worst.0 {
                worst = (error, *freq);
            }
        }
        println!(
            "{rate:>6} Hz  {name:<24} worst {:.6} dB at {:.0} Hz",
            worst.0, worst.1
        );
    }
}

#[test]
fn sweep_44100() {
    check(44_100.0);
}

#[test]
fn sweep_48000() {
    check(48_000.0);
}

#[test]
fn sweep_96000() {
    check(96_000.0);
}

#[test]
fn sweep_192000() {
    check(192_000.0);
}

/// The first M1 check, measured with steady tones instead of calculated.
#[test]
fn measured_gain_at_fc() {
    let rate = 48_000.0;
    for (kind, freq, expected) in [
        (Peak, 1_000.0, 6.0),
        (LowShelf, 105.0, 3.0),
        (HighShelf, 10_000.0, 3.0),
    ] {
        let eq = unity(vec![band(kind, freq, 6.0, 0.7)]);
        let mut tone: Vec<f32> = (0..96_000)
            .map(|n| (0.25 * (2.0 * PI * freq * f64::from(n) / rate).sin()) as f32)
            .collect();
        let dry = tone.clone();
        Processor::new(Chain::design(&eq, rate).unwrap()).process(&mut tone, 1);
        // The second half: settled, and a whole number of cycles.
        let gain = spectrum(&tone[48_000..], freq, rate) / spectrum(&dry[48_000..], freq, rate);
        let measured = 20.0 * gain.log10();
        println!("{kind:?} +6 dB at {freq} Hz: measured {measured:.5} dB, expected {expected}");
        assert!((measured - expected).abs() < 0.01);
    }
}
