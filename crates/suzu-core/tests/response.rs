//! M1 check: calculated gains, and auto preamp.

mod common;

use common::{RATES, Rng, band, profiles, unity};
use suzu_core::{
    BandKind::*, Biquad, CURVE_POINTS, Eq, EqError, Preamp, auto_preamp_db, peak_db, response,
};

#[test]
fn peak_has_its_full_gain_at_fc_and_shelves_have_half() {
    for rate in RATES {
        for freq in [20.0, 105.0, 1_000.0, 10_000.0, 20_000.0] {
            for q in [0.1, 0.7, 1.41, 10.0] {
                for gain in [-24.0, -6.0, 6.0, 24.0] {
                    for (kind, expected) in [
                        (Peak, gain),
                        (LowShelf, gain / 2.0),
                        (HighShelf, gain / 2.0),
                    ] {
                        let filter = Biquad::design(&band(kind, freq, gain, q), rate).unwrap();
                        let actual = filter.gain_db(freq, rate);
                        assert!(
                            (actual - expected).abs() < 1e-5,
                            "{kind:?} {freq} Hz {gain} dB Q {q} at {rate}: {actual}"
                        );
                    }
                }
            }
        }
    }
}

/// The cookbook's analogue formulas, frequency-warped by the bilinear
/// transform. They share nothing with the code's coefficients, so this catches
/// a wrong Q or a wrong slope.
#[test]
fn whole_curve_matches_the_analogue_formulas() {
    let mut rng = Rng::new(11);
    for case in 0..2_000 {
        let rate = RATES[case % RATES.len()];
        let b = rng.band();
        let a = 10f64.powf(b.gain_db / 40.0);
        let tan = |f: f64| (std::f64::consts::PI * f / rate).tan();
        let filter = Biquad::design(&b, rate).unwrap();
        for i in 0..40 {
            let freq = 20.0 * 1_000f64.powf(f64::from(i) / 39.0);
            // |c2 s^2 + c1 s + c0| at s = jw
            let w = tan(freq) / tan(b.freq_hz);
            let size = |c2: f64, c1: f64, c0: f64| (c0 - c2 * w * w).hypot(c1 * w);
            let slope = a.sqrt() / b.q;
            let gain = match b.kind {
                Peak => size(1.0, a / b.q, 1.0) / size(1.0, 1.0 / (a * b.q), 1.0),
                LowShelf => a * size(1.0, slope, a) / size(a, slope, 1.0),
                HighShelf => a * size(a, slope, 1.0) / size(1.0, slope, a),
            };
            let (expected, actual) = (20.0 * gain.log10(), filter.gain_db(freq, rate));
            assert!(
                (actual - expected).abs() < 1e-4,
                "{b:?} at {rate}, {freq} Hz: {actual} against {expected}"
            );
        }
    }
}

/// AutoEq worked out its own preamp for each preset, from the audible range
/// only. Our curve should agree there. Auto preamp may cut more, because it
/// also covers what lies outside.
#[test]
fn audible_peak_agrees_with_autoeq() {
    for (name, eq) in profiles() {
        let Preamp::Manual(theirs) = eq.preamp else {
            continue; // Flat
        };
        let curve = response(&eq.bands, 48_000.0).unwrap();
        let top = curve
            .iter()
            .max_by(|a, b| a.gain_db.total_cmp(&b.gain_db))
            .unwrap();
        let at_dc: f64 = eq
            .bands
            .iter()
            .map(|b| Biquad::design(b, 48_000.0).unwrap().gain_db(0.0, 48_000.0))
            .sum();
        let auto = auto_preamp_db(&eq.bands, 48_000.0).unwrap();
        println!(
            "{name}: AutoEq preamp {theirs}, audible peak {:+.2} at {:.0} Hz, {at_dc:+.2} at 0 Hz, auto preamp {auto}",
            top.gain_db, top.freq_hz
        );
        assert!((top.gain_db + theirs).abs() < 0.15, "{name}");
        assert!(auto <= -top.gain_db, "{name}");
    }
}

#[test]
fn curve_has_512_points_plus_each_enabled_fc() {
    let mut off = band(Peak, 777.0, 6.0, 1.0);
    off.enabled = false;
    let bands = [band(Peak, 1_234.0, 6.0, 1.0), off];
    let curve = response(&bands, 48_000.0).unwrap();
    assert_eq!(curve.len(), CURVE_POINTS + 1);
    assert!(curve.is_sorted_by_key(|p| p.freq_hz));
    assert!((curve[0].freq_hz - 20.0).abs() < 1e-9);
    assert!((curve[curve.len() - 1].freq_hz - 20_000.0).abs() < 1e-6);
    assert!(
        curve
            .iter()
            .any(|p| p.freq_hz == 1_234.0 && (p.gain_db - 6.0).abs() < 1e-9)
    );
}

#[test]
fn fc_is_clamped_below_nyquist() {
    let top = Biquad::design(&band(Peak, 20_000.0, 6.0, 1.0), 16_000.0).unwrap();
    assert!((top.gain_db(0.49 * 16_000.0, 16_000.0) - 6.0).abs() < 1e-6);
    let curve = response(&[band(Peak, 20_000.0, 6.0, 1.0)], 16_000.0).unwrap();
    assert!(
        curve
            .iter()
            .all(|p| p.freq_hz <= 8_000.0 && p.gain_db.is_finite())
    );
}

#[test]
fn auto_preamp_rounds_towards_more_cut() {
    let auto = |gain| auto_preamp_db(&[band(Peak, 1_000.0, gain, 1.0)], 48_000.0).unwrap();
    assert_eq!(auto(6.0), -6.0);
    assert_eq!(auto(6.2), -6.2);
    assert_eq!(auto(6.21), -6.3);
    assert_eq!(auto(6.29), -6.3);
    assert_eq!(auto(-6.0), 0.0);
    // Float noise is at its worst here.
    let low = [band(Peak, 20.0, 6.0, 10.0)];
    assert_eq!(auto_preamp_db(&low, 192_000.0).unwrap(), -6.0);
    let flat = Eq::default().preamp_db(48_000.0).unwrap();
    assert!(flat == 0.0 && flat.is_sign_positive());
}

#[test]
fn auto_preamp_covers_peaks_outside_the_audible_range() {
    // Half the gain at Fc, nearly all of it above 20 kHz or below 20 Hz.
    let high = [band(HighShelf, 20_000.0, 12.0, 0.7)];
    assert!(auto_preamp_db(&high, 192_000.0).unwrap() < -11.5);
    let low = [band(LowShelf, 20.0, 12.0, 0.7)];
    assert_eq!(auto_preamp_db(&low, 48_000.0).unwrap(), -12.0);
}

/// Compares the peak search with a grid about 100 times finer.
#[test]
fn no_enabled_curve_rises_above_its_auto_preamp() {
    let mut rng = Rng::new(7);
    for case in 0..60 {
        let rate = RATES[case % RATES.len()];
        let bands: Vec<_> = (0..1 + rng.below(20)).map(|_| rng.band()).collect();
        let filters: Vec<_> = bands
            .iter()
            .filter(|b| b.enabled)
            .map(|b| Biquad::design(b, rate).unwrap())
            .collect();
        let steps = 100_000;
        let brute = (0..=steps)
            .map(|i| (rate / 2.0).powf(f64::from(i) / f64::from(steps)))
            .map(|f| filters.iter().map(|b| b.gain_db(f, rate)).sum::<f64>())
            .fold(f64::NEG_INFINITY, f64::max);
        let peak = peak_db(&bands, rate).unwrap();
        assert!(
            peak >= brute - 1e-6,
            "case {case}: found {peak}, real {brute}"
        );
        let preamp = auto_preamp_db(&bands, rate).unwrap();
        assert!(brute + preamp <= 2e-5, "case {case}: {}", brute + preamp);
    }
}

#[test]
fn manual_preamp_reports_overshoot() {
    let mut eq = unity(vec![band(Peak, 1_000.0, 6.0, 1.0)]);
    assert!((eq.overshoot_db(48_000.0).unwrap() - 6.0).abs() < 1e-6);
    eq.preamp = Preamp::Manual(-7.0);
    assert_eq!(eq.overshoot_db(48_000.0).unwrap(), 0.0);
    for (name, mut eq) in profiles() {
        eq.preamp = Preamp::Auto;
        assert!(eq.overshoot_db(48_000.0).unwrap() < 1e-6, "{name}");
    }
}

#[test]
fn bad_numbers_are_errors() {
    let good = band(Peak, 1_000.0, 6.0, 1.0);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
        let mut b = good;
        b.freq_hz = bad;
        assert_eq!(Biquad::design(&b, 48_000.0), Err(EqError::Frequency));
        let mut b = good;
        b.gain_db = bad;
        assert_eq!(Biquad::design(&b, 48_000.0), Err(EqError::Gain));
        let mut b = good;
        b.q = bad;
        assert_eq!(Biquad::design(&b, 48_000.0), Err(EqError::Q));
        assert_eq!(Biquad::design(&good, bad), Err(EqError::SampleRate));
        assert_eq!(peak_db(&[], bad), Err(EqError::SampleRate));
        let eq = Eq {
            preamp: Preamp::Manual(bad),
            bands: vec![],
        };
        assert_eq!(eq.validate(), Err(EqError::Preamp));
    }
    assert_eq!(response(&[good; 21], 48_000.0), Err(EqError::TooManyBands));
    assert_eq!(unity(vec![good; 21]).validate(), Err(EqError::TooManyBands));
}
