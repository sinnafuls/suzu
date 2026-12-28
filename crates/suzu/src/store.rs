//! Profiles and app state on disk, under `%APPDATA%\Suzu`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use suzu_core::{Band, BandKind, Eq, Preamp};
use suzu_setup::process::Lock;

use crate::live::{self, DeviceEq};

const FILE_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub iem: String,
    pub notes: String,
    pub saved: Eq,
    /// Unsaved changes. They survive switching profile and restarting.
    pub draft: Option<Eq>,
    /// Where it came from, for profiles added from AutoEq.
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub measurer: String,
    pub rig: Option<String>,
    /// Its folder in AutoEq's results.
    pub path: String,
    /// The day it was added, as `2026-12-28`.
    pub added: String,
    /// The bands as they were, for "Reset to AutoEq".
    pub original: Eq,
}

impl Profile {
    pub fn current(&self) -> &Eq {
        self.draft.as_ref().unwrap_or(&self.saved)
    }
}

/// What the app remembers between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub eq_on: bool,
    pub show_tray: bool,
    /// Endpoint ID of the chosen output.
    pub device: Option<String>,
    pub collapsed: BTreeSet<String>,
    pub devices: BTreeMap<String, DeviceState>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceState {
    pub name: String,
    pub sample_rate: Option<f64>,
    /// The last profile used here. `None` is Flat.
    pub profile: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            eq_on: true,
            show_tray: true,
            device: None,
            collapsed: BTreeSet::new(),
            devices: BTreeMap::new(),
        }
    }
}

impl State {
    /// The output and profile in use.
    pub fn in_use(&self) -> (Option<&str>, Option<&str>) {
        let id = self.device.as_ref();
        let device = id.and_then(|id| self.devices.get(id));
        (
            id.map(String::as_str),
            device.and_then(|d| d.profile.as_deref()),
        )
    }

    /// Combines this process's changes since `base` with what the other one
    /// has written meanwhile. Where both changed the same thing, ours wins.
    pub fn merge(&self, base: &Self, disk: &Self) -> Self {
        fn pick<T: Clone + PartialEq>(mine: &T, base: &T, disk: &T) -> T {
            if mine == base { disk } else { mine }.clone()
        }
        let mut devices = disk.devices.clone();
        for (id, mine) in &self.devices {
            let base = base.devices.get(id).cloned().unwrap_or_default();
            let theirs = devices.entry(id.clone()).or_default();
            *theirs = DeviceState {
                name: pick(&mine.name, &base.name, &theirs.name),
                sample_rate: pick(&mine.sample_rate, &base.sample_rate, &theirs.sample_rate),
                profile: pick(&mine.profile, &base.profile, &theirs.profile),
            };
        }
        Self {
            version: self.version,
            eq_on: pick(&self.eq_on, &base.eq_on, &disk.eq_on),
            show_tray: pick(&self.show_tray, &base.show_tray, &disk.show_tray),
            device: pick(&self.device, &base.device, &disk.device),
            collapsed: pick(&self.collapsed, &base.collapsed, &disk.collapsed),
            devices,
        }
    }
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    live: PathBuf,
}

/// Everything read at startup, and the files that could not be.
pub struct Loaded {
    pub profiles: Vec<Profile>,
    pub state: State,
    pub unreadable: Vec<String>,
}

impl Store {
    /// `root` is for the user's files, `live` for the one the engine reads.
    pub fn new(root: PathBuf, live: PathBuf) -> Self {
        Self { root, live }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A name for system-wide objects. Test folders each get their own.
    pub fn shared_name(&self, what: &str) -> String {
        let mut hasher = DefaultHasher::new();
        self.root.to_string_lossy().to_lowercase().hash(&mut hasher);
        format!("Suzu-{what}-{:016x}", hasher.finish())
    }

    /// Hold this from reading shared files until they are written.
    pub fn lock(&self) -> io::Result<Lock> {
        Lock::take(&self.shared_name("files"))
    }

    pub fn write_live(&self, eqs: &[DeviceEq]) -> io::Result<()> {
        live::write(&self.live, eqs)
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    fn profile_path(&self, id: &str) -> PathBuf {
        self.profiles_dir().join(format!("{id}.toml"))
    }

    fn state_path(&self) -> PathBuf {
        self.root.join("state.toml")
    }

    /// Bad files are reported and left alone.
    pub fn load(&self) -> Loaded {
        let mut profiles = Vec::new();
        let mut unreadable = Vec::new();
        for entry in fs::read_dir(self.profiles_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            let id = path.file_stem().unwrap_or_default().to_string_lossy();
            match read_limited(&path).and_then(|text| parse_profile(&id, &text)) {
                Ok(profile) => profiles.push(profile),
                Err(_) => unreadable.push(entry.file_name().to_string_lossy().into_owned()),
            }
        }
        let state = match read_limited(&self.state_path()) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|_| {
                unreadable.push("state.toml".into());
                State::default()
            }),
            Err(_) => State::default(),
        };
        Loaded {
            profiles,
            state,
            unreadable,
        }
    }

    pub fn save_profile(&self, profile: &Profile) -> io::Result<()> {
        let file = ProfileFile {
            version: 1,
            id: profile.id.clone(),
            name: profile.name.clone(),
            iem: profile.iem.clone(),
            notes: profile.notes.clone(),
            eq: EqFile::from(&profile.saved),
            draft: profile.draft.as_ref().map(EqFile::from),
            source: profile.source.as_ref().map(SourceFile::from),
        };
        write_toml(&self.profile_path(&profile.id), &file)
    }

    pub fn delete_profile(&self, id: &str) -> io::Result<()> {
        fs::remove_file(self.profile_path(id))
    }

    /// `None` when there is none, or it makes no sense.
    pub fn read_state(&self) -> Option<State> {
        toml::from_str(&read_limited(&self.state_path()).ok()?).ok()
    }

    pub fn save_state(&self, state: &State) -> io::Result<()> {
        write_toml(&self.state_path(), state)
    }
}

/// An ID for a new profile: readable, safe as a file name and not in use.
pub fn new_id(iem: &str, name: &str, taken: &[Profile]) -> String {
    let mut slug = String::new();
    for c in format!("{iem} {name}").chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if c != '\'' && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    // The number also keeps clear of names Windows reserves, such as `con`.
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "profile" } else { slug };
    (1..)
        .map(|n| format!("{slug}-{n}"))
        .find(|id| taken.iter().all(|p| p.id != *id))
        .unwrap_or_default()
}

/// Reads a text file of at most 64 KB.
pub fn read_limited(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    fs::File::open(path)?
        .take(FILE_LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > FILE_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "larger than 64 KB",
        ));
    }
    Ok(text)
}

/// Writes a temporary file beside the target, then renames it into place, so a
/// reader never sees half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_data()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_toml(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let text = toml::to_string(value).map_err(io::Error::other)?;
    write_atomic(path, text.as_bytes())
}

#[derive(Serialize, Deserialize)]
struct ProfileFile {
    version: u32,
    id: String,
    name: String,
    iem: String,
    #[serde(default)]
    notes: String,
    eq: EqFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft: Option<EqFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<SourceFile>,
}

#[derive(Serialize, Deserialize)]
struct SourceFile {
    measurer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rig: Option<String>,
    path: String,
    added: String,
    original: EqFile,
}

impl From<&Source> for SourceFile {
    fn from(source: &Source) -> Self {
        Self {
            measurer: source.measurer.clone(),
            rig: source.rig.clone(),
            path: source.path.clone(),
            added: source.added.clone(),
            original: EqFile::from(&source.original),
        }
    }
}

impl SourceFile {
    fn into_source(self) -> io::Result<Source> {
        Ok(Source {
            measurer: self.measurer,
            rig: self.rig,
            path: self.path,
            added: self.added,
            original: self.original.into_eq()?,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct EqFile {
    auto_preamp: bool,
    /// Only used when auto preamp is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preamp_db: Option<f64>,
    #[serde(default)]
    bands: Vec<BandFile>,
}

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

fn parse_profile(id: &str, text: &str) -> io::Result<Profile> {
    let file: ProfileFile = toml::from_str(text).map_err(io::Error::other)?;
    Ok(Profile {
        // The file name decides, so a copied file is a separate profile.
        id: id.to_owned(),
        name: file.name,
        iem: file.iem,
        notes: file.notes,
        saved: file.eq.into_eq()?,
        draft: file.draft.map(EqFile::into_eq).transpose()?,
        source: file.source.map(SourceFile::into_source).transpose()?,
    })
}

impl EqFile {
    fn into_eq(self) -> io::Result<Eq> {
        let eq = Eq {
            preamp: match self.preamp_db {
                Some(db) if !self.auto_preamp => Preamp::Manual(db),
                _ => Preamp::Auto,
            },
            bands: self.bands.into_iter().map(Band::from).collect(),
        };
        eq.validate().map_err(io::Error::other)?;
        Ok(eq)
    }
}

impl From<&Eq> for EqFile {
    fn from(eq: &Eq) -> Self {
        Self {
            auto_preamp: eq.preamp == Preamp::Auto,
            preamp_db: match eq.preamp {
                Preamp::Auto => None,
                Preamp::Manual(db) => Some(db),
            },
            bands: eq.bands.iter().map(BandFile::from).collect(),
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_from_both_processes_survive() {
        let mut base = State::default();
        let device = |profile: &str| DeviceState {
            name: "dac".into(),
            sample_rate: Some(48_000.0),
            profile: Some(profile.into()),
        };
        base.device = Some("a".into());
        base.devices.insert("a".into(), device("one"));
        let (mut mine, mut disk) = (base.clone(), base.clone());
        mine.collapsed.insert("KE4".into());
        mine.devices.insert("b".into(), device("mine"));
        disk.eq_on = false;
        disk.devices.insert("a".into(), device("theirs"));

        let merged = mine.merge(&base, &disk);
        assert!(!merged.eq_on && merged.collapsed.contains("KE4"));
        assert_eq!(merged.devices["a"], device("theirs"));
        assert_eq!(merged.devices["b"], device("mine"));

        mine.devices.insert("a".into(), device("ours"));
        assert_eq!(mine.merge(&base, &disk).devices["a"], device("ours"));
    }
}
