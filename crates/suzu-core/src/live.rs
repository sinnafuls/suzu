//! `active.toml`: what every output should play right now, and the engine's
//! answer. The app writes the one and the engine the other.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::band::{Band, BandKind, Eq, EqError, Preamp};

/// Neither side reads a larger file.
pub const FILE_LIMIT: u64 = 64 * 1024;
const VERSION: u32 = 1;

/// The EQ for one output, with its preamp already worked out.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceEq {
    /// Windows' endpoint ID: `{0.0.0.00000000}.{guid}`.
    pub device: String,
    pub bands: Vec<Band>,
    pub preamp_db: f64,
}

#[derive(Serialize, Deserialize)]
struct LiveFile {
    version: u32,
    #[serde(default)]
    devices: Vec<DeviceFile>,
}

#[derive(Serialize, Deserialize)]
struct DeviceFile {
    id: String,
    preamp_db: f64,
    #[serde(default)]
    bands: Vec<BandFile>,
}

pub fn write_live(eqs: &[DeviceEq]) -> Result<String, LiveError> {
    let devices = eqs.iter().map(|eq| DeviceFile {
        id: eq.device.clone(),
        preamp_db: eq.preamp_db,
        bands: eq.bands.iter().map(BandFile::from).collect(),
    });
    let file = LiveFile {
        version: VERSION,
        devices: devices.collect(),
    };
    let text = toml::to_string(&file).map_err(|e| LiveError::Syntax(e.to_string()))?;
    if text.len() as u64 > FILE_LIMIT {
        return Err(LiveError::TooLarge);
    }
    Ok(text)
}

/// Reads what [`write_live`] wrote. The numbers are not checked yet.
pub fn read_live(text: &str) -> Result<Vec<DeviceEq>, LiveError> {
    if text.len() as u64 > FILE_LIMIT {
        return Err(LiveError::TooLarge);
    }
    let file: LiveFile =
        toml::from_str(text).map_err(|e| LiveError::Syntax(e.message().to_owned()))?;
    if file.version != VERSION {
        return Err(LiveError::Version(file.version));
    }
    let devices = file.devices.into_iter().map(|d| DeviceEq {
        device: d.id,
        bands: d.bands.into_iter().map(Band::from).collect(),
        preamp_db: d.preamp_db,
    });
    Ok(devices.collect())
}

/// What one output should play, with every number checked. An output that is
/// not in the file plays Flat. `guid` is the last part of its endpoint ID.
pub fn live_eq(text: &str, guid: &str) -> Result<Eq, LiveError> {
    let found = read_live(text)?.into_iter().find(|eq| {
        let last = eq.device.rsplit('.').next();
        last.is_some_and(|last| last.eq_ignore_ascii_case(guid))
    });
    let Some(found) = found else {
        return Ok(Eq::default());
    };
    let eq = Eq {
        preamp: Preamp::Manual(found.preamp_db),
        bands: found.bands,
    };
    eq.validate().map_err(LiveError::Eq)?;
    Ok(eq)
}

#[derive(Clone, Debug, PartialEq)]
pub enum LiveError {
    TooLarge,
    Syntax(String),
    Version(u32),
    Eq(EqError),
}

impl fmt::Display for LiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("larger than 64 KB"),
            Self::Syntax(why) => f.write_str(why),
            Self::Version(version) => write!(f, "unknown version {version}"),
            Self::Eq(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for LiveError {}

/// What the engine says about one output, in `status-{guid}.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EngineStatus {
    /// The engine's version.
    pub version: String,
    /// `false` once the output has stopped. If Windows' audio process died, it
    /// still says `true`, and `process` is gone.
    pub running: bool,
    pub process: u32,
    pub sample_rate: f64,
    pub channels: u32,
    /// When it started on this output, in seconds since 1970.
    pub loaded: u64,
    /// Why the live file is not in use, if it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A band as it is in every file of Suzu's.
#[derive(Serialize, Deserialize)]
pub struct BandFile {
    on: bool,
    #[serde(rename = "type")]
    kind: KindFile,
    freq_hz: f64,
    gain_db: f64,
    q: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KindFile {
    Peak,
    LowShelf,
    HighShelf,
}

impl From<BandFile> for Band {
    fn from(b: BandFile) -> Self {
        Self {
            enabled: b.on,
            kind: match b.kind {
                KindFile::Peak => BandKind::Peak,
                KindFile::LowShelf => BandKind::LowShelf,
                KindFile::HighShelf => BandKind::HighShelf,
            },
            freq_hz: b.freq_hz,
            gain_db: b.gain_db,
            q: b.q,
        }
    }
}

impl From<&Band> for BandFile {
    fn from(b: &Band) -> Self {
        Self {
            on: b.enabled,
            kind: match b.kind {
                BandKind::Peak => KindFile::Peak,
                BandKind::LowShelf => KindFile::LowShelf,
                BandKind::HighShelf => KindFile::HighShelf,
            },
            freq_hz: b.freq_hz,
            gain_db: b.gain_db,
            q: b.q,
        }
    }
}
