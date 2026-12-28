//! The engine trusts nothing in `active.toml`.

mod common;

use common::{Rng, band, profiles};
use suzu_core::*;

const GUID: &str = "{40566B93-91E8-4EED-A9A0-80BBD1E9528A}";
const DEVICE: &str = "{0.0.0.00000000}.{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";

fn text(eq: &Eq) -> String {
    let device = DeviceEq {
        device: DEVICE.into(),
        bands: eq.bands.clone(),
        preamp_db: eq.preamp_db(48_000.0).unwrap(),
    };
    write_live(&[device]).unwrap()
}

#[test]
fn what_is_written_is_what_is_read() {
    for (name, eq) in profiles() {
        let read = live_eq(&text(&eq), GUID).unwrap();
        assert_eq!(read.bands, eq.bands, "{name}");
        let preamp = eq.preamp_db(48_000.0).unwrap();
        assert_eq!(read.preamp, Preamp::Manual(preamp));
        let other = GUID.replace('4', "5");
        assert_eq!(live_eq(&text(&eq), &other).unwrap(), Eq::default());
    }
}

#[test]
fn bad_files_are_refused() {
    let good = text(&unity_band());
    let bad = |text: &str| live_eq(text, GUID).unwrap_err();
    assert!(matches!(bad("x"), LiveError::Syntax(_)));
    assert_eq!(
        bad(&good.replace("version = 1", "version = 7")),
        LiveError::Version(7)
    );
    assert_eq!(
        bad(&good.replace("1000.0", "nan")),
        LiveError::Eq(EqError::Frequency)
    );
    assert_eq!(bad(&"#".repeat(70_000)), LiveError::TooLarge);
    let full = DeviceEq {
        device: DEVICE.into(),
        bands: vec![band(BandKind::Peak, 1_000.0, 1.0, 1.0); MAX_BANDS],
        preamp_db: 0.0,
    };
    assert!(write_live(&vec![full.clone(); 10]).is_ok());
    assert_eq!(write_live(&vec![full; 100]), Err(LiveError::TooLarge));
}

fn unity_band() -> Eq {
    common::unity(vec![band(BandKind::Peak, 1_000.0, 6.0, 1.0)])
}

/// Damages good files in every way, and lets nothing through that is not a
/// sane EQ.
#[test]
fn damaged_files_never_give_a_bad_eq() {
    let mut rng = Rng::new(11);
    let sources: Vec<Vec<u8>> = profiles()
        .iter()
        .map(|(_, eq)| text(eq).into_bytes())
        .collect();
    let words = [
        "nan",
        "-inf",
        "1e308",
        "-",
        "[[",
        "]",
        "\"",
        "\n",
        "0x7fffffffffffffff",
        "= {",
    ];
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..20_000 {
        let mut bytes = sources[rng.below(sources.len())].clone();
        for _ in 0..=rng.below(4) {
            let at = rng.below(bytes.len());
            match rng.below(4) {
                0 => bytes[at] = rng.next() as u8,
                1 => bytes.truncate(at.max(1)),
                2 => drop(bytes.splice(at..at, words[rng.below(words.len())].bytes())),
                _ => drop(bytes.drain(at..(at + 1 + rng.below(9)).min(bytes.len() - 1).max(at))),
            }
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        match live_eq(&text, GUID) {
            Ok(eq) => {
                eq.validate().unwrap();
                Chain::design(&eq, 48_000.0).unwrap();
                accepted += 1;
            }
            Err(_) => refused += 1,
        }
    }
    println!("{accepted} still fine, {refused} refused");
    assert!(accepted > 100 && refused > 1_000);
}
