//! Sending the EQ to whatever plays it.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use suzu_core::{Band, export};

use crate::store::{read_limited, write_atomic};

/// The EQ for one output, with its preamp already worked out.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceEq {
    pub device: String,
    pub bands: Vec<Band>,
    pub preamp_db: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    NotInstalled,
    /// Installed, but `config.txt` does not load Suzu's file yet.
    NotLinked,
    /// `config.txt` loads Suzu's file. This does not prove that Equalizer APO
    /// is switched on for the output.
    Linked,
    Error(String),
}

pub trait Backend {
    fn status(&self) -> Status;
    /// Replaces the EQ of every output at once.
    fn apply(&mut self, eqs: &[DeviceEq]) -> io::Result<()>;
}

const OUR_FILE: &str = "suzu.txt";
pub const INCLUDE_LINE: &str = "Include: suzu.txt";

/// Writes `suzu.txt` for an existing Equalizer APO install.
pub struct EqApoBackend {
    dir: Option<PathBuf>,
}

impl EqApoBackend {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir }
    }

    pub fn find() -> Self {
        #[cfg(feature = "dev-tools")]
        if let Some(dir) = std::env::var_os("SUZU_EQAPO_DIR") {
            return Self::new(Some(dir.into()));
        }
        Self::new(suzu_setup::equalizer_apo_config_dir())
    }

    pub fn config_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join("config.txt"))
    }

    /// Other commands in `config.txt`. They run as well as Suzu's EQ.
    pub fn other_commands(&self) -> Vec<String> {
        let text = self.config_path().and_then(|path| read_lossy(&path).ok());
        text.iter()
            .flat_map(|text| commands(text))
            .filter(|line| !is_our_include(line))
            .map(str::to_owned)
            .collect()
    }

    /// Adds [`INCLUDE_LINE`] to the end of `config.txt`, after copying the file
    /// to a new backup. Returns the backup's path.
    ///
    /// Only call this once the user has seen the change and agreed to it.
    pub fn link(&mut self) -> io::Result<PathBuf> {
        let config = self
            .config_path()
            .ok_or_else(|| io::Error::other("Equalizer APO is not installed"))?;
        let before = fs::read(&config)?;
        if before.contains(&0) {
            return Err(io::Error::other("config.txt is not plain text"));
        }
        // Included files must exist before they are included.
        let ours = config.with_file_name(OUR_FILE);
        if !ours.exists() {
            write_atomic(&ours, render(&[]).as_bytes())?;
        }
        let backup = back_up(&config, &before)?;
        let mut line = String::new();
        if !before.is_empty() && !before.ends_with(b"\n") {
            line.push_str("\r\n");
        }
        line.push_str(INCLUDE_LINE);
        line.push_str("\r\n");
        // Appending leaves every existing byte, and the file's permissions, alone.
        OpenOptions::new()
            .append(true)
            .open(&config)?
            .write_all(line.as_bytes())?;
        Ok(backup)
    }
}

impl Backend for EqApoBackend {
    fn status(&self) -> Status {
        let Some(config) = self.config_path() else {
            return Status::NotInstalled;
        };
        match read_lossy(&config) {
            Ok(text) if commands(&text).any(is_our_include) => Status::Linked,
            Ok(_) => Status::NotLinked,
            Err(error) => Status::Error(format!("Can't read config.txt: {error}")),
        }
    }

    fn apply(&mut self, eqs: &[DeviceEq]) -> io::Result<()> {
        match &self.dir {
            Some(dir) => write_atomic(&dir.join(OUR_FILE), render(eqs).as_bytes()),
            None => Ok(()),
        }
    }
}

fn read_lossy(path: &Path) -> io::Result<String> {
    match read_limited(path) {
        // Old config files can be in a local code page. Commands are ASCII.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
        }
        result => result,
    }
}

fn commands(text: &str) -> impl Iterator<Item = &str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#') && line.contains(':'))
}

fn is_our_include(line: &str) -> bool {
    line.split_once(':').is_some_and(|(command, file)| {
        command.trim().eq_ignore_ascii_case("include") && file.trim().eq_ignore_ascii_case(OUR_FILE)
    })
}

fn back_up(config: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    for n in 1..1000 {
        let path = config.with_file_name(match n {
            1 => "config.suzu-backup.txt".to_owned(),
            n => format!("config.suzu-backup-{n}.txt"),
        });
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("too many old backups"))
}

/// One section per output, matched by the GUID at the end of its ID.
fn render(eqs: &[DeviceEq]) -> String {
    let mut out = String::from("# Written by Suzu. Edits here are overwritten.\n");
    for eq in eqs {
        let guid = eq.device.rsplit('.').next().unwrap_or(&eq.device);
        out.push_str(&format!("\nDevice: {guid}\n"));
        out.push_str(&export(&eq.bands, eq.preamp_db));
    }
    // Lines after our Include must not inherit the last section's device.
    out.push_str("\nDevice: all\n");
    out.replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use suzu_core::{Preamp, import};

    const ID: &str = "{0.0.0.00000000}.{40566b93-91e8-4eed-a9a0-80bbd1e9528a}";

    #[test]
    fn linking_adds_one_line_and_keeps_a_backup() {
        for original in [
            &b"Preamp: -6 dB\r\nInclude: example.txt\r\n"[..],
            b"# caf\xe9\r\nPreamp: -6 dB", // code page 1252, no final newline
            b"",
        ] {
            let dir = TempDir::new();
            let config = dir.path().join("config.txt");
            fs::write(&config, original).unwrap();
            let mut backend = EqApoBackend::new(Some(dir.path().into()));
            assert_eq!(backend.status(), Status::NotLinked);

            let backup = backend.link().unwrap();
            assert_eq!(backend.status(), Status::Linked);
            assert_eq!(fs::read(&backup).unwrap(), original);
            let after = fs::read(&config).unwrap();
            assert!(after.starts_with(original));
            let added = String::from_utf8(after[original.len()..].to_vec()).unwrap();
            assert_eq!(added.trim_start(), "Include: suzu.txt\r\n");
            assert!(dir.path().join("suzu.txt").exists());

            fs::write(&config, "something else").unwrap();
            let second = backend.link().unwrap();
            assert_ne!(backup, second);
            assert_eq!(fs::read(&backup).unwrap(), original);
        }
    }

    #[test]
    fn a_commented_out_include_does_not_count() {
        let dir = TempDir::new();
        let config = dir.path().join("config.txt");
        let backend = EqApoBackend::new(Some(dir.path().into()));
        fs::write(&config, "# Include: suzu.txt\nPreamp: -6 dB\n").unwrap();
        assert_eq!(backend.status(), Status::NotLinked);
        assert_eq!(backend.other_commands(), ["Preamp: -6 dB"]);
        fs::write(&config, "include:suzu.txt").unwrap();
        assert_eq!(backend.status(), Status::Linked);
        assert!(backend.other_commands().is_empty());
        fs::remove_file(&config).unwrap();
        assert!(matches!(backend.status(), Status::Error(_)));
    }

    #[test]
    fn applying_writes_only_our_file() {
        let dir = TempDir::new();
        fs::write(dir.path().join("config.txt"), "Preamp: -6 dB\n").unwrap();
        let preset = import(include_str!(
            "../../suzu-core/tests/presets/kiwi-ears-ke4.txt"
        ));
        let eq = DeviceEq {
            device: ID.into(),
            bands: preset.bands.clone(),
            preamp_db: -4.3,
        };
        let mut backend = EqApoBackend::new(Some(dir.path().into()));
        backend.apply(&[eq]).unwrap();

        let text = fs::read_to_string(dir.path().join("suzu.txt")).unwrap();
        assert!(
            text.contains(
                "\r\nDevice: {40566b93-91e8-4eed-a9a0-80bbd1e9528a}\r\nPreamp: -4.3 dB\r\n"
            )
        );
        assert!(text.ends_with("\r\nDevice: all\r\n"));
        let back = import(&text);
        assert_eq!(back.bands, preset.bands);
        assert_eq!(back.into_eq().preamp, Preamp::Manual(-4.3));
        assert_eq!(
            fs::read(dir.path().join("config.txt")).unwrap(),
            b"Preamp: -6 dB\n"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn nothing_happens_without_equalizer_apo() {
        let mut backend = EqApoBackend::new(None);
        assert_eq!(backend.status(), Status::NotInstalled);
        backend.apply(&[]).unwrap();
        assert!(backend.link().is_err());
    }
}
