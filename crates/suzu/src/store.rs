//! Profiles and app state on disk, under `%APPDATA%\Suzu`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use suzu_core::{Band, BandKind, Eq, Preamp};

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
            device: None,
            collapsed: BTreeSet::new(),
            devices: BTreeMap::new(),
        }
    }
}

pub struct Store {
    root: PathBuf,
}

/// Everything read at startup, and the files that could not be.
pub struct Loaded {
    pub profiles: Vec<Profile>,
    pub state: State,
    pub unreadable: Vec<String>,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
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
        };
        write_toml(&self.profile_path(&profile.id), &file)
    }

    pub fn delete_profile(&self, id: &str) -> io::Result<()> {
        fs::remove_file(self.profile_path(id))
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
struct BandFile {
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
    })
}

impl EqFile {
    fn into_eq(self) -> io::Result<Eq> {
        let eq = Eq {
            preamp: match self.preamp_db {
                Some(db) if !self.auto_preamp => Preamp::Manual(db),
                _ => Preamp::Auto,
            },
            bands: self
                .bands
                .into_iter()
                .map(|b| Band {
                    enabled: b.on,
                    kind: match b.kind {
                        KindFile::Peak => BandKind::Peak,
                        KindFile::LowShelf => BandKind::LowShelf,
                        KindFile::HighShelf => BandKind::HighShelf,
                    },
                    freq_hz: b.freq_hz,
                    gain_db: b.gain_db,
                    q: b.q,
                })
                .collect(),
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
            bands: eq
                .bands
                .iter()
                .map(|b| BandFile {
                    on: b.enabled,
                    kind: match b.kind {
                        BandKind::Peak => KindFile::Peak,
                        BandKind::LowShelf => KindFile::LowShelf,
                        BandKind::HighShelf => KindFile::HighShelf,
                    },
                    freq_hz: b.freq_hz,
                    gain_db: b.gain_db,
                    q: b.q,
                })
                .collect(),
        }
    }
}
