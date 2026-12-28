//! Writing `active.toml`, which the audio engine reads.

use std::io;
use std::path::Path;

use suzu_core::{DeviceEq, write_live};

use crate::store::{read_limited, write_atomic};

/// Replaces the EQ of every output at once. Leaves the file alone when it
/// already says the same.
pub fn write(path: &Path, eqs: &[DeviceEq]) -> io::Result<()> {
    let text = write_live(eqs).map_err(io::Error::other)?;
    if read_limited(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    write_atomic(path, text.as_bytes())
}

#[cfg(test)]
pub fn read(path: &Path) -> Vec<DeviceEq> {
    suzu_core::read_live(&read_limited(path).unwrap()).unwrap()
}
