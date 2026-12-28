//! Bands, biquads, response curve and text format. No Windows code, no I/O.
//!
//! The UI and the engine both use this crate, so the drawn curve and the
//! processed audio come from the same coefficients.
#![forbid(unsafe_code)]

mod band;
mod biquad;
mod processor;
mod response;
mod text;

pub use band::{
    Band, BandKind, Eq, EqError, FREQ_RANGE, GAIN_RANGE, MAX_BANDS, PREAMP_RANGE, Preamp, Q_RANGE,
    SAMPLE_RATE_RANGE,
};
pub use biquad::Biquad;
pub use processor::{CROSSFADE_SECONDS, Chain, Processor, RateMismatch};
pub use response::{CURVE_POINTS, CurvePoint, auto_preamp_db, peak_db, response};
pub use text::{Import, SkipReason, Skipped, export, import};
