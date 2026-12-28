//! Shared by the tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use suzu_core::{Band, BandKind, Eq, import};
use suzu_setup::OutputDevice;

use crate::model::Model;
use crate::store::Store;

/// A new folder, removed at the end of the test.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("suzu-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `n` ordinary bands.
pub fn bands(n: usize) -> Eq {
    Eq {
        bands: (0..n)
            .map(|i| Band {
                enabled: true,
                kind: BandKind::Peak,
                freq_hz: 100.0 * (i + 1) as f64,
                gain_db: 2.0,
                q: 1.0,
            })
            .collect(),
        ..Eq::default()
    }
}

pub fn preset_text(name: &str) -> String {
    let path = format!("../suzu-core/tests/presets/{name}.txt");
    std::fs::read_to_string(path).unwrap()
}

pub fn preset(name: &str) -> Eq {
    import(&preset_text(name)).into_eq()
}

pub fn device(id: &str, is_default: bool) -> OutputDevice {
    OutputDevice {
        id: id.into(),
        name: id.into(),
        full_name: format!("Speakers ({id})"),
        sample_rate: Some(48_000.0),
        connected: true,
        is_default,
    }
}

pub fn store_in(dir: &TempDir) -> Store {
    Store::new(dir.path().join("Suzu"), dir.path().join("live/active.toml"))
}

/// A model with one output, "dac".
pub fn model_in(dir: &TempDir) -> Model {
    let (mut model, unreadable) = Model::load(store_in(dir));
    assert!(unreadable.is_empty());
    model.set_devices(vec![device("dac", true)]);
    model
}
