use crate::band::{Band, EqError, FREQ_RANGE, MAX_BANDS, SAMPLE_RATE_RANGE};
use crate::biquad::Biquad;

pub const CURVE_POINTS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurvePoint {
    pub freq_hz: f64,
    pub gain_db: f64,
}

/// The summed curve of the enabled bands, without preamp: [`CURVE_POINTS`]
/// log-spaced points plus each enabled band's Fc, in frequency order.
///
/// It stops short of 20 kHz when the sample rate is too low to reach it.
pub fn response(bands: &[Band], sample_rate: f64) -> Result<Vec<CurvePoint>, EqError> {
    let sum = Sum::new(bands, sample_rate)?;
    let (low, high) = (*FREQ_RANGE.start(), FREQ_RANGE.end().min(sum.top_hz()));
    Ok(sum.sample(low, high, CURVE_POINTS))
}

/// Highest point of the summed curve, searched from 0 Hz to half the sample
/// rate. A shelf near either end of the audible range peaks outside it.
pub fn peak_db(bands: &[Band], sample_rate: f64) -> Result<f64, EqError> {
    let sum = Sum::new(bands, sample_rate)?;
    let nyquist = sample_rate / 2.0;
    let points = sum.sample(1.0, nyquist, 2 * CURVE_POINTS);
    let mut peak = sum.gain_db(0.0);
    for (i, point) in points.iter().enumerate() {
        let left = points[i.saturating_sub(1)];
        let right = points[(i + 1).min(points.len() - 1)];
        if point.gain_db >= left.gain_db && point.gain_db >= right.gain_db {
            // The real top can sit between two points.
            peak = peak
                .max(point.gain_db)
                .max(sum.refine(left.freq_hz, right.freq_hz));
        }
    }
    Ok(peak)
}

/// `-max(0, peak)`, rounded towards more cut to 0.1 dB.
pub fn auto_preamp_db(bands: &[Band], sample_rate: f64) -> Result<f64, EqError> {
    // The margin stops float noise from turning a 6.0 dB peak into -6.1.
    let tenths = (peak_db(bands, sample_rate)?.max(0.0) * 10.0 - 1e-4).ceil();
    // `0.0 -` rather than `-`, so Flat gives 0 and not -0.
    Ok(0.0 - tenths.max(0.0) / 10.0)
}

struct Sum {
    filters: Vec<(f64, Biquad)>,
    sample_rate: f64,
}

impl Sum {
    fn new(bands: &[Band], sample_rate: f64) -> Result<Self, EqError> {
        if bands.len() > MAX_BANDS {
            return Err(EqError::TooManyBands);
        }
        if !SAMPLE_RATE_RANGE.contains(&sample_rate) {
            return Err(EqError::SampleRate);
        }
        let filters = bands
            .iter()
            .filter(|band| band.enabled)
            .map(|band| Ok((band.freq_hz, Biquad::design(band, sample_rate)?)))
            .collect::<Result<_, EqError>>()?;
        Ok(Self {
            filters,
            sample_rate,
        })
    }

    fn top_hz(&self) -> f64 {
        0.49 * self.sample_rate
    }

    fn gain_db(&self, freq_hz: f64) -> f64 {
        self.filters
            .iter()
            .map(|(_, filter)| filter.gain_db(freq_hz, self.sample_rate))
            .sum()
    }

    fn sample(&self, low: f64, high: f64, count: usize) -> Vec<CurvePoint> {
        let step = (high / low).ln() / (count - 1) as f64;
        let mut freqs: Vec<f64> = (0..count)
            .map(|i| (low * (step * i as f64).exp()).min(high))
            .chain(self.filters.iter().map(|(fc, _)| fc.min(self.top_hz())))
            .collect();
        freqs.sort_by(f64::total_cmp);
        freqs
            .into_iter()
            .map(|freq_hz| CurvePoint {
                freq_hz,
                gain_db: self.gain_db(freq_hz),
            })
            .collect()
    }

    /// Golden-section search for the maximum between two frequencies.
    fn refine(&self, mut low: f64, mut high: f64) -> f64 {
        const RATIO: f64 = 0.618_033_988_749_895;
        let mut best = f64::NEG_INFINITY;
        for _ in 0..24 {
            let span = RATIO * (high - low);
            let (left, right) = (high - span, low + span);
            let (at_left, at_right) = (self.gain_db(left), self.gain_db(right));
            best = best.max(at_left).max(at_right);
            if at_left > at_right {
                high = right;
            } else {
                low = left;
            }
        }
        best
    }
}
