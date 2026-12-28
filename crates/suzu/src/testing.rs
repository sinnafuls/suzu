//! Shared by the tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use suzu_core::{Band, BandKind, EngineStatus, Eq, import};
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

/// An ID like Windows' own.
pub const DAC: &str = "{0.0.0.00000000}.{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";

/// What the engine says while it plays on [`DAC`], as far as this process is it.
pub fn status() -> EngineStatus {
    EngineStatus {
        version: "0.1.0".into(),
        running: true,
        process: std::process::id(),
        sample_rate: 192_000.0,
        channels: 2,
        loaded: 1,
        error: None,
    }
}

pub fn write_status(dir: &TempDir, status: &EngineStatus) {
    let folder = dir.path().join("live");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("status-{}.toml", &DAC[17..]));
    std::fs::write(path, toml::to_string(status).unwrap()).unwrap();
}

/// A model with one output, "dac".
pub fn model_in(dir: &TempDir) -> Model {
    let (mut model, unreadable) = Model::load(store_in(dir));
    assert!(unreadable.is_empty());
    model.set_devices(vec![device("dac", true)]);
    model
}

/// Stands in for AutoEq on this PC, so that tests never go online.
pub struct FakeAutoEq {
    pub host: String,
    pub offline: Arc<AtomicBool>,
    pub requests: Arc<AtomicU32>,
}

impl FakeAutoEq {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake = Self {
            host: format!("http://{}", listener.local_addr().unwrap()),
            offline: Arc::default(),
            requests: Arc::default(),
        };
        let (offline, requests) = (fake.offline.clone(), fake.requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                requests.fetch_add(1, Ordering::Relaxed);
                if offline.load(Ordering::Relaxed) {
                    continue;
                }
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(n) if n > 0 => request.extend_from_slice(&buffer[..n]),
                        _ => break,
                    }
                }
                let request = String::from_utf8_lossy(&request);
                let body = Self::body(request.split(' ').nth(1).unwrap_or(""));
                let (status, body) = match body {
                    Some(body) => ("200 OK", body),
                    None => ("404 Not Found", String::new()),
                };
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nETag: \"1\"\r\nConnection: close\r\n\r\n{body}"
                );
            }
        });
        fake
    }

    fn body(path: &str) -> Option<String> {
        if path.ends_with("/INDEX.md") {
            Some(
                "- [Kiwi Ears KE4](./Jaytiss/in-ear/KE4) by Jaytiss\n\
                 - [TANGZU Wan'er 2](./Filk/in-ear/Waner) by Filk on 711\n\
                 - [TANGZU Wan'er 2](./Gone/in-ear/Gone) by Gone\n"
                    .into(),
            )
        } else if path.ends_with("/KE4%20ParametricEQ.txt") {
            Some(preset_text("kiwi-ears-ke4"))
        } else if path.ends_with("/Waner%20ParametricEQ.txt") {
            Some(preset_text("tangzu-waner-2"))
        } else {
            None
        }
    }

    pub fn client(&self, dir: &TempDir) -> suzu_autoeq::Client {
        suzu_autoeq::Client::with_host(dir.path().join("cache"), &self.host, false)
    }
}
