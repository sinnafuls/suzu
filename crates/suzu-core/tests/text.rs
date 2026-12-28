//! M1 checks: round trips and fuzzing.

mod common;

use std::panic::catch_unwind;

use common::{PRESETS, Rng, band};
use suzu_core::{
    BandKind::*, EqError, Import, MAX_BANDS, PREAMP_RANGE, Preamp, SkipReason, export, import,
};

fn round_trip(first: &Import) {
    let text = export(&first.bands, first.preamp_db.unwrap_or(0.0));
    let second = import(&text);
    assert_eq!(second.skipped, [], "{text}");
    assert_eq!(second.bands, first.bands, "{text}");
    assert_eq!(
        second.preamp_db,
        Some(first.preamp_db.unwrap_or(0.0)),
        "{text}"
    );
}

#[test]
fn autoeq_presets_round_trip_to_the_same_text() {
    for (name, text) in PRESETS {
        let first = import(text);
        assert_eq!(first.skipped, [], "{name}");
        assert_eq!(first.bands.len(), 10, "{name}");
        round_trip(&first);
        let exported = export(&first.bands, first.preamp_db.unwrap());
        assert!(exported.lines().eq(text.lines()), "{name}:\n{exported}");
    }
}

#[test]
fn any_valid_bands_round_trip() {
    let mut rng = Rng::new(1);
    for _ in 0..20_000 {
        round_trip(&Import {
            preamp_db: Some(rng.between(*PREAMP_RANGE.start(), *PREAMP_RANGE.end())),
            bands: (0..rng.below(MAX_BANDS + 1)).map(|_| rng.band()).collect(),
            skipped: vec![],
        });
    }
}

#[test]
fn reads_the_example_from_the_plan() {
    let result = import(
        "Preamp: -6.2 dB\n\
         Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
         Filter 2: ON PK Fc 3000 Hz Gain -2.5 dB Q 1.41\n\
         Filter 3: OFF HSC Fc 10000 Hz Gain 2.0 dB Q 0.70\n",
    );
    let mut off = band(HighShelf, 10_000.0, 2.0, 0.7);
    off.enabled = false;
    assert_eq!(result.preamp_db, Some(-6.2));
    assert_eq!(
        result.bands,
        [
            band(LowShelf, 105.0, 5.5, 0.7),
            band(Peak, 3_000.0, -2.5, 1.41),
            off
        ]
    );
    assert_eq!(result.skipped, []);
}

#[test]
fn skipped_lines_are_listed_with_their_numbers() {
    let text = "\u{feff}# comment\r\n\
        \r\n\
        Channel: L\r\n\
        preamp: -3 db\r\n\
        Filter: on pk fc 100 hz gain 1 db q 1\r\n\
        Filter 2: ON LPQ Fc 100 Hz Q 0.7\r\n\
        Filter 3: ON PK Fc 100 Hz Gain 1 dB\r\n\
        Filter 4: ON PK Fc 5 Hz Gain 1 dB Q 1\r\n\
        Filter 5: ON PK Fc 100 Hz Gain NaN dB Q 1\r\n\
        Filter 6: ON PK Fc 100 Hz Gain 1 dB Q 11\r\n\
        Filter 7: ON PK Fc 100 Hz Gain 1 dB Q 1 extra\r\n\
        Preamp: -4 dB\r\n\
        nonsense";
    let result = import(text);
    assert_eq!(result.preamp_db, Some(-3.0));
    assert_eq!(result.bands, [band(Peak, 100.0, 1.0, 1.0)]);
    let skipped: Vec<_> = result.skipped.iter().map(|s| (s.line, s.reason)).collect();
    use SkipReason::*;
    assert_eq!(
        skipped,
        [
            (3, UnknownLine),
            (6, UnknownFilter),
            (7, Malformed),
            (8, Invalid(EqError::Frequency)),
            (9, Invalid(EqError::Gain)),
            (10, Invalid(EqError::Q)),
            (11, Malformed),
            (12, SecondPreamp),
            (13, UnknownLine),
        ]
    );
    assert_eq!(result.skipped[0].text, "Channel: L");
}

#[test]
fn a_file_without_a_preamp_keeps_auto_on() {
    let line = "Filter 1: ON PK Fc 100 Hz Gain 6 dB Q 1\n";
    assert_eq!(import(line).into_eq().preamp, Preamp::Auto);
    let with_preamp = format!("Preamp: -6 dB\n{line}");
    assert_eq!(import(&with_preamp).into_eq().preamp, Preamp::Manual(-6.0));
}

#[test]
fn bands_past_the_limit_are_skipped() {
    let result = import(&"Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n".repeat(23));
    assert_eq!(result.bands.len(), MAX_BANDS);
    let lines: Vec<_> = result.skipped.iter().map(|s| s.line).collect();
    assert_eq!(lines, [21, 22, 23]);
    assert!(
        result
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::Invalid(EqError::TooManyBands))
    );
}

/// Damages real presets with awkward pieces and random bytes. Whatever comes
/// out must be in range and survive a round trip.
#[test]
fn fuzzing_never_panics() {
    const PIECES: &[&str] = &[
        "Preamp",
        "Filter",
        "Filter 1:",
        ":",
        "::",
        "#",
        "ON",
        "OFF",
        "PK",
        "LSC",
        "HSC",
        "None",
        "Fc",
        "Hz",
        "Gain",
        "dB",
        "Q",
        "NaN",
        "inf",
        "-inf",
        "1e999",
        "-1e-999",
        "1e-320",
        "-0",
        "0",
        "+5",
        ".5",
        "5.",
        "-",
        "0x10",
        "1,5",
        "99999999999999999999999999",
        " ",
        "\t",
        "\r",
        "\n",
        "\r\n",
        "\0",
        "\u{feff}",
        "\u{a0}",
        "\u{2028}",
        "é",
        "錫",
        "🔔",
        "\u{301}",
        "Filter 1: ON PK Fc 100 Hz Gain 1 dB Q 1\n",
        "Preamp: -1 dB\n",
    ];
    const SEEDS: u64 = 8;
    const RUNS: usize = 25_000;

    let (mut bands, mut skipped) = (0, 0);
    let workers: Vec<_> = (0..SEEDS)
        .map(|seed| {
            std::thread::spawn(move || {
                let mut rng = Rng::new(0x5359 + seed * 7_919);
                let (mut bands, mut skipped) = (0, 0);
                for run in 0..RUNS {
                    let mut bytes = match rng.below(4) {
                        0 => Vec::new(),
                        n => PRESETS[n - 1].1.as_bytes().to_vec(),
                    };
                    for _ in 0..1 + rng.below(24) {
                        let at = rng.below(bytes.len() + 1);
                        let end = (at + rng.below(12)).min(bytes.len());
                        match rng.below(4) {
                            0 => drop(bytes.drain(at..end)),
                            1 => bytes.insert(at, rng.next() as u8),
                            2 => {
                                drop(bytes.splice(at..end, PIECES[rng.below(PIECES.len())].bytes()))
                            }
                            _ => {
                                drop(bytes.splice(at..at, PIECES[rng.below(PIECES.len())].bytes()))
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    let result = catch_unwind(|| {
                        let result = import(&text);
                        assert!(result.bands.len() <= MAX_BANDS);
                        assert!(result.bands.iter().all(|b| b.validate().is_ok()));
                        assert!(result.preamp_db.is_none_or(|p| PREAMP_RANGE.contains(&p)));
                        round_trip(&result);
                        (result.bands.len(), result.skipped.len())
                    });
                    let counts =
                        result.unwrap_or_else(|_| panic!("seed {seed}, run {run}: {text:?}"));
                    bands += counts.0;
                    skipped += counts.1;
                }
                (bands, skipped)
            })
        })
        .collect();
    for worker in workers {
        let counts = worker.join().unwrap();
        bands += counts.0;
        skipped += counts.1;
    }
    println!(
        "{} inputs, {bands} bands read, {skipped} lines skipped",
        SEEDS as usize * RUNS
    );
    // Proof that the damage reaches both paths.
    assert!(bands > 100_000 && skipped > 100_000);
}
