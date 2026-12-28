//! AutoEq / Equalizer APO text.

use std::fmt::{self, Write};

use crate::band::{Band, BandKind, Eq, EqError, MAX_BANDS, PREAMP_RANGE, Preamp};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Import {
    /// `None` when the file has no usable `Preamp` line.
    pub preamp_db: Option<f64>,
    pub bands: Vec<Band>,
    pub skipped: Vec<Skipped>,
}

impl Import {
    /// Keeps the file's preamp. Without one, auto preamp stays on, so the
    /// boosts are not left uncovered.
    pub fn into_eq(self) -> Eq {
        Eq {
            preamp: self.preamp_db.map_or(Preamp::Auto, Preamp::Manual),
            bands: self.bands,
        }
    }
}

/// A line that was not imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    /// Counted from 1.
    pub line: usize,
    pub text: String,
    pub reason: SkipReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// Not a `Preamp` or `Filter` line.
    UnknownLine,
    /// A filter other than PK, LSC or HSC.
    UnknownFilter,
    /// A known line with a missing, extra or unreadable part.
    Malformed,
    /// Only the first preamp counts.
    SecondPreamp,
    Invalid(EqError),
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownLine => f.write_str("not a preamp or filter line"),
            Self::UnknownFilter => f.write_str("filter type is not PK, LSC or HSC"),
            Self::Malformed => f.write_str("could not be read"),
            Self::SecondPreamp => f.write_str("the file already has a preamp"),
            Self::Invalid(error) => error.fmt(f),
        }
    }
}

/// Reads everything it can and lists the rest in [`Import::skipped`].
pub fn import(text: &str) -> Import {
    let mut result = Import::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Err(reason) = import_line(line, &mut result) {
            result.skipped.push(Skipped {
                line: index + 1,
                text: line.to_owned(),
                reason,
            });
        }
    }
    result
}

fn import_line(line: &str, result: &mut Import) -> Result<(), SkipReason> {
    let (head, body) = line.split_once(':').ok_or(SkipReason::UnknownLine)?;
    let mut head = head.split_whitespace();
    let keyword = head.next().unwrap_or_default();
    let number = head.next();
    let head_ok = head.next().is_none();

    if keyword.eq_ignore_ascii_case("preamp") {
        if !head_ok || number.is_some() {
            return Err(SkipReason::Malformed);
        }
        let mut words = body.split_whitespace();
        let db = value(&mut words)?;
        unit(&mut words, "dB")?;
        end(&mut words)?;
        if !PREAMP_RANGE.contains(&db) {
            return Err(SkipReason::Invalid(EqError::Preamp));
        }
        if result.preamp_db.is_some() {
            return Err(SkipReason::SecondPreamp);
        }
        result.preamp_db = Some(db);
        Ok(())
    } else if keyword.eq_ignore_ascii_case("filter") {
        // Equalizer APO allows `Filter:` with no number.
        let number_ok = number.is_none_or(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if !head_ok || !number_ok {
            return Err(SkipReason::Malformed);
        }
        let band = band(body)?;
        if result.bands.len() == MAX_BANDS {
            return Err(SkipReason::Invalid(EqError::TooManyBands));
        }
        result.bands.push(band);
        Ok(())
    } else {
        Err(SkipReason::UnknownLine)
    }
}

fn band(body: &str) -> Result<Band, SkipReason> {
    let mut words = body.split_whitespace();
    let words = &mut words;
    let enabled = match words.next() {
        Some(word) if word.eq_ignore_ascii_case("ON") => true,
        Some(word) if word.eq_ignore_ascii_case("OFF") => false,
        _ => return Err(SkipReason::Malformed),
    };
    let kind = match words.next() {
        Some(word) if word.eq_ignore_ascii_case("PK") => BandKind::Peak,
        Some(word) if word.eq_ignore_ascii_case("LSC") => BandKind::LowShelf,
        Some(word) if word.eq_ignore_ascii_case("HSC") => BandKind::HighShelf,
        Some(_) => return Err(SkipReason::UnknownFilter),
        None => return Err(SkipReason::Malformed),
    };
    unit(words, "Fc")?;
    let freq_hz = value(words)?;
    unit(words, "Hz")?;
    unit(words, "Gain")?;
    let gain_db = value(words)?;
    unit(words, "dB")?;
    unit(words, "Q")?;
    let q = value(words)?;
    end(words)?;

    let band = Band {
        enabled,
        kind,
        freq_hz,
        gain_db,
        q,
    };
    band.validate().map_err(SkipReason::Invalid)?;
    Ok(band)
}

fn value<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<f64, SkipReason> {
    words
        .next()
        .and_then(|word| word.parse().ok())
        .ok_or(SkipReason::Malformed)
}

fn unit<'a>(words: &mut impl Iterator<Item = &'a str>, expected: &str) -> Result<(), SkipReason> {
    match words.next() {
        Some(word) if word.eq_ignore_ascii_case(expected) => Ok(()),
        _ => Err(SkipReason::Malformed),
    }
}

fn end<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<(), SkipReason> {
    match words.next() {
        None => Ok(()),
        Some(_) => Err(SkipReason::Malformed),
    }
}

/// Writes the text format. Importing the result gives back the same numbers.
pub fn export(bands: &[Band], preamp_db: f64) -> String {
    let mut out = format!("Preamp: {} dB\n", number(preamp_db, 1));
    for (index, band) in bands.iter().enumerate() {
        let state = if band.enabled { "ON" } else { "OFF" };
        let kind = match band.kind {
            BandKind::Peak => "PK",
            BandKind::LowShelf => "LSC",
            BandKind::HighShelf => "HSC",
        };
        let _ = writeln!(
            out,
            "Filter {}: {state} {kind} Fc {} Hz Gain {} dB Q {}",
            index + 1,
            number(band.freq_hz, 0),
            number(band.gain_db, 1),
            number(band.q, 2),
        );
    }
    out
}

/// At least `decimals` places, and more when rounding would change the value.
fn number(value: f64, decimals: usize) -> String {
    let value = value + 0.0; // -0 becomes 0
    let short = format!("{value:.decimals$}");
    if short.parse() == Ok(value) {
        short
    } else {
        value.to_string()
    }
}
