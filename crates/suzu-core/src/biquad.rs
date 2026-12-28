use std::f64::consts::PI;

use crate::band::{Band, BandKind, EqError, SAMPLE_RATE_RANGE};

/// Second-order filter, normalised so that a0 = 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

/// Transposed direct form II memory.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct State {
    z1: f64,
    z2: f64,
}

impl State {
    pub(crate) fn is_below(&self, limit: f64) -> bool {
        self.z1.abs() < limit && self.z2.abs() < limit
    }

    pub(crate) fn drop_below(&mut self, limit: f64) {
        if self.is_below(limit) {
            *self = Self::default();
        }
    }
}

impl Biquad {
    /// RBJ Audio EQ Cookbook. Ignores `band.enabled`.
    pub fn design(band: &Band, sample_rate: f64) -> Result<Self, EqError> {
        band.validate()?;
        if !SAMPLE_RATE_RANGE.contains(&sample_rate) {
            return Err(EqError::SampleRate);
        }
        let freq = band.freq_hz.min(0.49 * sample_rate);
        let (sin, cos) = (2.0 * PI * freq / sample_rate).sin_cos();
        let a = 10f64.powf(band.gain_db / 40.0);
        let alpha = sin / (2.0 * band.q);

        let (b0, b1, b2, a0, a1, a2) = match band.kind {
            BandKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            BandKind::LowShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - k),
                    (a + 1.0) + (a - 1.0) * cos + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - k,
                )
            }
            BandKind::HighShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - k),
                    (a + 1.0) - (a - 1.0) * cos + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - k,
                )
            }
        };
        Self::checked([b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0])
    }

    fn checked([b0, b1, b2, a1, a2]: [f64; 5]) -> Result<Self, EqError> {
        let finite = [b0, b1, b2, a1, a2].iter().all(|c| c.is_finite());
        // Both poles are inside the unit circle.
        let stable = a2.abs() < 1.0 && a1.abs() < 1.0 + a2;
        if finite && stable {
            Ok(Self { b0, b1, b2, a1, a2 })
        } else {
            Err(EqError::Unstable)
        }
    }

    /// Gain at one frequency, from 0 Hz to half the sample rate.
    pub fn gain_db(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        // |b0 + b1 z^-1 + b2 z^-2|^2, arranged to stay accurate at low frequencies.
        let phi = (PI * freq_hz / sample_rate).sin().powi(2);
        let power = |c0: f64, c1: f64, c2: f64| {
            (c0 + c1 + c2).powi(2) - 4.0 * (c0 * c1 + 4.0 * c0 * c2 + c1 * c2) * phi
                + 16.0 * c0 * c2 * phi * phi
        };
        10.0 * (power(self.b0, self.b1, self.b2) / power(1.0, self.a1, self.a2)).log10()
    }

    #[inline]
    pub(crate) fn tick(&self, state: &mut State, x: f64) -> f64 {
        let y = self.b0 * x + state.z1;
        state.z1 = self.b1 * x - self.a1 * y + state.z2;
        state.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unstable_or_non_finite_coefficients_are_rejected() {
        for bad in [
            [1.0, 0.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, -2.0, 0.99],
            [f64::NAN, 0.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0, f64::NAN],
            [f64::INFINITY, 0.0, 0.0, 0.0, 0.0],
        ] {
            assert_eq!(Biquad::checked(bad), Err(EqError::Unstable), "{bad:?}");
        }
    }
}
