//! `active.toml`: what every output should play right now. This is the file the
//! audio engine will read.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use suzu_core::Band;

use crate::store::{BandFile, read_limited, write_atomic};

/// The EQ for one output, with its preamp already worked out.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceEq {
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

/// Replaces the EQ of every output at once. Leaves the file alone when it
/// already says the same.
pub fn write(path: &Path, eqs: &[DeviceEq]) -> io::Result<()> {
    let devices = eqs.iter().map(|eq| DeviceFile {
        id: eq.device.clone(),
        preamp_db: eq.preamp_db,
        bands: eq.bands.iter().map(BandFile::from).collect(),
    });
    let file = LiveFile {
        version: 1,
        devices: devices.collect(),
    };
    let text = toml::to_string(&file).map_err(io::Error::other)?;
    if read_limited(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    write_atomic(path, text.as_bytes())
}

#[cfg(test)]
pub fn read(path: &Path) -> Vec<DeviceEq> {
    let file: LiveFile = toml::from_str(&read_limited(path).unwrap()).unwrap();
    assert_eq!(file.version, 1);
    file.devices
        .into_iter()
        .map(|d| DeviceEq {
            device: d.id,
            bands: d.bands.into_iter().map(Band::from).collect(),
            preamp_db: d.preamp_db,
        })
        .collect()
}
