use std::fmt;

use crate::band::{Eq, EqError, MAX_BANDS, SAMPLE_RATE_RANGE};
use crate::biquad::{Biquad, State};

pub const CROSSFADE_SECONDS: f64 = 0.010;

/// Louder samples than this (+24 dB over full scale) are no music. Without a
/// limit, one of them could ring in the filters for minutes.
const MAX_INPUT: f64 = 16.0;

/// Filter memory below this (-600 dB) is dropped, long before it gets so small
/// that the processor slows down over it.
const TINY: f64 = 1e-30;
/// Memory below this (-200 dB) cannot be heard, once the sound has stopped.
const INAUDIBLE: f64 = 1e-10;

/// Front left and front right. Other channels only get the preamp.
const EQ_CHANNELS: usize = 2;

/// Ready-to-run coefficients for one [`Eq`] at one sample rate.
///
/// Design it on a normal thread. It is plain data, so handing it to the audio
/// thread allocates and frees nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chain {
    /// One slot per band, `None` when off, so a band keeps its slot when
    /// another one is toggled.
    filters: [Option<Biquad>; MAX_BANDS],
    gain: f64,
    sample_rate: f64,
}

impl Chain {
    pub fn design(eq: &Eq, sample_rate: f64) -> Result<Self, EqError> {
        let preamp_db = eq.preamp_db(sample_rate)?;
        let mut chain = Self::flat(sample_rate)?;
        chain.gain = 10f64.powf(preamp_db / 20.0);
        for (slot, band) in chain.filters.iter_mut().zip(&eq.bands) {
            // Designed even when off, so a bad band is always an error.
            let filter = Biquad::design(band, sample_rate)?;
            *slot = band.enabled.then_some(filter);
        }
        Ok(chain)
    }

    /// Changes nothing: output is bit-identical to input.
    pub fn flat(sample_rate: f64) -> Result<Self, EqError> {
        if !SAMPLE_RATE_RANGE.contains(&sample_rate) {
            return Err(EqError::SampleRate);
        }
        Ok(Self {
            filters: [None; MAX_BANDS],
            gain: 1.0,
            sample_rate,
        })
    }

    fn is_flat(&self) -> bool {
        self.gain == 1.0 && self.filters.iter().all(Option::is_none)
    }
}

#[derive(Clone, Copy)]
struct Voice {
    chain: Chain,
    states: [[State; MAX_BANDS]; EQ_CHANNELS],
}

impl Voice {
    fn new(chain: Chain) -> Self {
        Self {
            chain,
            states: [[State::default(); MAX_BANDS]; EQ_CHANNELS],
        }
    }

    #[inline]
    fn tick(&mut self, channel: usize, input: f64) -> f64 {
        let mut x = input * self.chain.gain;
        if let Some(states) = self.states.get_mut(channel) {
            for (filter, state) in self.chain.filters.iter().zip(states) {
                if let Some(filter) = filter {
                    x = filter.tick(state, x);
                }
            }
        }
        x
    }

    fn drop_below(&mut self, limit: f64) {
        for state in self.states.iter_mut().flatten() {
            state.drop_below(limit);
        }
    }
}

/// Runs audio through a [`Chain`]. Nothing here allocates, locks or panics.
pub struct Processor {
    current: Voice,
    /// The chain being faded in, and how many frames of the fade are done.
    incoming: Option<(Voice, u32)>,
    /// The newest chain to arrive during a fade. It gets the next one.
    waiting: Option<Chain>,
    fade_frames: u32,
}

impl Processor {
    pub fn new(chain: Chain) -> Self {
        Self {
            current: Voice::new(chain),
            incoming: None,
            waiting: None,
            fade_frames: (CROSSFADE_SECONDS * chain.sample_rate).round() as u32,
        }
    }

    /// Crossfades to a new chain. On an error the current one keeps playing.
    pub fn set_chain(&mut self, chain: Chain) -> Result<(), RateMismatch> {
        if chain.sample_rate != self.current.chain.sample_rate {
            return Err(RateMismatch);
        }
        if self.incoming.is_some() {
            self.waiting = Some(chain);
        } else {
            self.start_fade(chain);
        }
        Ok(())
    }

    fn start_fade(&mut self, chain: Chain) {
        // Keeping each filter's memory means a small change barely rings. A band
        // that is or was off has none, only what it left when it last ran.
        let mut states = self.current.states;
        for channel in &mut states {
            let filters = self.current.chain.filters.iter().zip(&chain.filters);
            for (state, (old, new)) in channel.iter_mut().zip(filters) {
                if old.is_none() || new.is_none() {
                    *state = State::default();
                }
            }
        }
        self.incoming = Some((Voice { chain, states }, 0));
    }

    /// Whether [`Self::process`] would change nothing, so it can be skipped.
    pub fn is_flat(&self) -> bool {
        self.incoming.is_none() && self.current.chain.is_flat()
    }

    /// Call this when the input is silent. Returns whether the filters have
    /// gone silent too, so that the output is nothing but zeros.
    pub fn has_died_away(&mut self) -> bool {
        let quiet = |voice: &Voice| voice.states.iter().flatten().all(|s| s.is_below(INAUDIBLE));
        if self.incoming.is_some() || !quiet(&self.current) {
            return false;
        }
        self.current.drop_below(INAUDIBLE);
        true
    }

    /// Processes interleaved frames in place. A trailing partial frame is left
    /// alone.
    pub fn process(&mut self, samples: &mut [f32], channels: usize) {
        if channels == 0 {
            return;
        }
        for frame in samples.chunks_exact_mut(channels) {
            match &mut self.incoming {
                None => {
                    for (channel, sample) in frame.iter_mut().enumerate() {
                        *sample = self.current.tick(channel, finite(*sample)) as f32;
                    }
                }
                Some((incoming, done)) => {
                    *done += 1;
                    let t = f64::from(*done) / f64::from(self.fade_frames);
                    // Smoothstep: a straight fade has an audible-band corner at
                    // each end.
                    let mix = t * t * (3.0 - 2.0 * t);
                    for (channel, sample) in frame.iter_mut().enumerate() {
                        let x = finite(*sample);
                        let old = self.current.tick(channel, x);
                        let new = incoming.tick(channel, x);
                        *sample = (old + (new - old) * mix) as f32;
                    }
                    if *done >= self.fade_frames {
                        self.current = *incoming;
                        self.incoming = None;
                        if let Some(chain) = self.waiting.take() {
                            self.start_fade(chain);
                        }
                    }
                }
            }
        }
        self.current.drop_below(TINY);
        if let Some((incoming, _)) = &mut self.incoming {
            incoming.drop_below(TINY);
        }
    }
}

/// One NaN or infinity would stay in the filters' memory for good.
#[inline]
fn finite(sample: f32) -> f64 {
    if sample.is_finite() {
        f64::from(sample).clamp(-MAX_INPUT, MAX_INPUT)
    } else {
        0.0
    }
}

/// The chain was designed for a different sample rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateMismatch;

impl fmt::Display for RateMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the filters were designed for a different sample rate")
    }
}

impl std::error::Error for RateMismatch {}
