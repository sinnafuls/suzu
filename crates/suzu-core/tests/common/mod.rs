#![allow(dead_code)] // each test file uses a different part

use suzu_core::{Band, BandKind, Eq, Preamp, import};

pub const RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

/// The IEM profiles from `tests/presets`. The TANCHJIM Bunny G has no AutoEq
/// preset, so it starts from Flat.
pub const PRESETS: [(&str, &str); 3] = [
    (
        "Kiwi Ears KE4",
        include_str!("../presets/kiwi-ears-ke4.txt"),
    ),
    (
        "TANGZU Wan'er 2",
        include_str!("../presets/tangzu-waner-2.txt"),
    ),
    (
        "TANGZU Wan'er S.G",
        include_str!("../presets/tangzu-waner-sg.txt"),
    ),
];

pub fn profiles() -> Vec<(&'static str, Eq)> {
    let mut profiles: Vec<_> = PRESETS
        .iter()
        .map(|(name, text)| (*name, import(text).into_eq()))
        .collect();
    profiles.push(("TANCHJIM Bunny G (Flat)", Eq::default()));
    profiles
}

pub fn band(kind: BandKind, freq_hz: f64, gain_db: f64, q: f64) -> Band {
    Band {
        enabled: true,
        kind,
        freq_hz,
        gain_db,
        q,
    }
}

pub fn unity(bands: Vec<Band>) -> Eq {
    Eq {
        preamp: Preamp::Manual(0.0),
        bands,
    }
}

/// xorshift64*: repeatable, and no dependency.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) as usize) % n
    }

    pub fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn band(&mut self) -> Band {
        Band {
            enabled: self.below(5) != 0,
            kind: [BandKind::Peak, BandKind::LowShelf, BandKind::HighShelf][self.below(3)],
            freq_hz: self
                .between(20f64.ln(), 20_000f64.ln())
                .exp()
                .clamp(20.0, 20_000.0),
            gain_db: self.between(-24.0, 24.0),
            q: self.between(0.1f64.ln(), 10f64.ln()).exp().clamp(0.1, 10.0),
        }
    }
}
