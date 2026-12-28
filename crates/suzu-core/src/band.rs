use std::fmt;
use std::ops::RangeInclusive;

use crate::response::{auto_preamp_db, peak_db};

pub const MAX_BANDS: usize = 20;
pub const FREQ_RANGE: RangeInclusive<f64> = 20.0..=20_000.0;
pub const GAIN_RANGE: RangeInclusive<f64> = -24.0..=24.0;
pub const Q_RANGE: RangeInclusive<f64> = 0.1..=10.0;
/// The low end is what auto preamp needs if every band is a full boost at the
/// same frequency.
pub const PREAMP_RANGE: RangeInclusive<f64> = -24.0 * MAX_BANDS as f64..=24.0;
pub const SAMPLE_RATE_RANGE: RangeInclusive<f64> = 8_000.0..=768_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BandKind {
    Peak,
    LowShelf,
    HighShelf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub enabled: bool,
    pub kind: BandKind,
    pub freq_hz: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl Band {
    /// NaN and infinity fail too: no range contains them.
    pub fn validate(&self) -> Result<(), EqError> {
        if !FREQ_RANGE.contains(&self.freq_hz) {
            Err(EqError::Frequency)
        } else if !GAIN_RANGE.contains(&self.gain_db) {
            Err(EqError::Gain)
        } else if !Q_RANGE.contains(&self.q) {
            Err(EqError::Q)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preamp {
    /// Just enough cut to bring the highest point of the curve down to 0 dB.
    Auto,
    Manual(f64),
}

/// A whole EQ setting. The default is Flat.
#[derive(Clone, Debug, PartialEq)]
pub struct Eq {
    pub preamp: Preamp,
    pub bands: Vec<Band>,
}

impl Default for Eq {
    fn default() -> Self {
        Self {
            preamp: Preamp::Auto,
            bands: Vec::new(),
        }
    }
}

impl Eq {
    pub fn validate(&self) -> Result<(), EqError> {
        if self.bands.len() > MAX_BANDS {
            return Err(EqError::TooManyBands);
        }
        if let Preamp::Manual(db) = self.preamp
            && !PREAMP_RANGE.contains(&db)
        {
            return Err(EqError::Preamp);
        }
        self.bands.iter().try_for_each(Band::validate)
    }

    /// The preamp in use. Auto depends on the sample rate, because the top of
    /// the curve does.
    pub fn preamp_db(&self, sample_rate: f64) -> Result<f64, EqError> {
        self.validate()?;
        match self.preamp {
            Preamp::Auto => auto_preamp_db(&self.bands, sample_rate),
            Preamp::Manual(db) => Ok(db),
        }
    }

    /// How far a full-scale tone between 20 Hz and 20 kHz can go over 0 dB. Zero
    /// means it cannot.
    pub fn overshoot_db(&self, sample_rate: f64) -> Result<f64, EqError> {
        let total = peak_db(&self.bands, sample_rate)? + self.preamp_db(sample_rate)?;
        Ok(total.max(0.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqError {
    Frequency,
    Gain,
    Q,
    Preamp,
    TooManyBands,
    SampleRate,
    /// The maths gave a filter that is not finite or not stable.
    Unstable,
}

impl fmt::Display for EqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, range, unit) = match self {
            Self::Frequency => ("frequency", FREQ_RANGE, " Hz"),
            Self::Gain => ("gain", GAIN_RANGE, " dB"),
            Self::Q => ("Q", Q_RANGE, ""),
            Self::Preamp => ("preamp", PREAMP_RANGE, " dB"),
            Self::SampleRate => ("sample rate", SAMPLE_RATE_RANGE, " Hz"),
            Self::TooManyBands => return write!(f, "more than {MAX_BANDS} bands"),
            Self::Unstable => return f.write_str("unstable filter"),
        };
        write!(
            f,
            "{name} must be {} to {}{unit}",
            range.start(),
            range.end()
        )
    }
}

impl std::error::Error for EqError {}
