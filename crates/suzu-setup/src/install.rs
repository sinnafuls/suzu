//! Installing the engine and taking it out again.
//!
//! Each job is first worked out as a list of [`Step`]s. The dry run prints that
//! list and the real run carries it out, so both are always the same.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::backup::{self, Before};
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;

use crate::registry::{Key, Value};
use crate::system;

pub const CLSID: &str = "{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}";
const NAME: &str = "Suzu EQ";
const CLASS: &str = r"SOFTWARE\Classes\CLSID\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}";
const EFFECT: &str =
    r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}";
const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
const UNSIGNED: &str = "DisableProtectedAudioDG";
const OUTPUTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
const EQUALIZER_APO: &str = r"SOFTWARE\EqualizerAPO";

/// Followed by the number of one effect slot.
const SLOTS: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},";
const MODE_EFFECT: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
/// The old pair, the mode effect, and the list of mode effects.
const TAKEN_BY: [u32; 4] = [1, 2, 6, 14];
const NO_EFFECT: &str = "{00000000-0000-0000-0000-000000000000}";
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6";
const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// Windows sets this after an effect has failed to load ten times.
const EFFECTS_OFF: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

const ENHANCEMENTS: &str = "audio enhancements are turned off for this output in Windows' settings";

const DLL: &str = "suzu_apo.dll";
/// The DLL that was in use before a newer one took its place.
const OLD_DLL: &str = "suzu_apo.old.dll";
const SETUP: &str = "suzu-setup.exe";
const RECOVER: &str = "recover.ps1";
pub const RECOVER_SCRIPT: &str = include_str!("../recover.ps1");

/// One change to the PC.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    RestorePoint,
    MakeFolder(PathBuf),
    CopyFile {
        from: PathBuf,
        to: PathBuf,
    },
    WriteFile {
        to: PathBuf,
        contents: Vec<u8>,
    },
    /// Works on a DLL that is in use too, unlike writing to it.
    MoveFile {
        from: PathBuf,
        to: PathBuf,
    },
    DeleteFile(PathBuf),
    /// The same, but it does not matter if that fails.
    Tidy(PathBuf),
    CreateKey(String),
    DeleteKey(String),
    SetValue {
        key: String,
        name: String,
        to: Value,
        was: Option<Value>,
    },
    DeleteValue {
        key: String,
        name: String,
        was: Value,
    },
    RestartAudio,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let named = |name: &str| {
            if name.is_empty() {
                "(default)".into()
            } else {
                name.to_owned()
            }
        };
        match self {
            Self::RestorePoint => write!(
                f,
                "create a restore point named \"Before Suzu engine\", unless there is one"
            ),
            Self::MakeFolder(path) => write!(f, "make the folder {}", path.display()),
            Self::CopyFile { from, to } => {
                write!(f, "copy {}\n      to {}", from.display(), to.display())
            }
            Self::WriteFile { to, contents } => {
                write!(f, "write {} ({} bytes)", to.display(), contents.len())
            }
            Self::MoveFile { from, to } => {
                write!(f, "rename {}\n      to {}", from.display(), to.display())
            }
            Self::DeleteFile(path) | Self::Tidy(path) => write!(f, "delete {}", path.display()),
            Self::CreateKey(key) => write!(f, "create the key HKLM\\{key}"),
            Self::DeleteKey(key) => write!(f, "delete the key HKLM\\{key}"),
            Self::SetValue { key, name, to, was } => {
                write!(
                    f,
                    "set in HKLM\\{key}\n      {} = {to}\n      now: ",
                    named(name)
                )?;
                match was {
                    Some(was) => write!(f, "{was}"),
                    None => write!(f, "not present"),
                }
            }
            Self::DeleteValue { key, name, was } => {
                write!(
                    f,
                    "remove from HKLM\\{key}\n      {}\n      now: {was}",
                    named(name)
                )
            }
            Self::RestartAudio => write!(
                f,
                "restart Windows Audio and the services that depend on it"
            ),
        }
    }
}

/// What a real run needs besides the registry and files.
pub trait Machine {
    fn create_restore_point(&mut self) -> io::Result<()>;
    fn restart_audio(&mut self) -> io::Result<()>;
}

pub struct Installer<'a> {
    pub hive: &'a Key,
    /// `C:\Program Files\Suzu`.
    pub folder: PathBuf,
}

fn stop<T>(why: impl Into<String>) -> io::Result<T> {
    Err(io::Error::other(why.into()))
}

/// The part of an endpoint ID that names its key: `{guid}`.
pub fn output_key(id: &str) -> io::Result<&str> {
    let guid = id.rsplit('.').next().unwrap_or("");
    let shape = guid.len() == 38
        && guid.char_indices().all(|(i, c)| match i {
            0 => c == '{',
            37 => c == '}',
            9 | 14 | 19 | 24 => c == '-',
            _ => c.is_ascii_hexdigit(),
        });
    if shape {
        Ok(guid)
    } else {
        stop(format!("{id} is not an output's ID"))
    }
}

/// Whether Windows lets the engine work on an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The output does not use the engine, or the engine is not installed.
    Missing,
    /// The output did use it, until Windows or a driver reset its settings.
    Reset,
    /// Windows only loads signed effects, and the engine is not signed.
    Protected,
    /// Audio enhancements are turned off for the output.
    EffectsOff,
    Connected,
}

/// Looks at this PC's settings for an output, without changing anything. What
/// cannot be read counts as missing.
pub fn link(id: &str) -> Link {
    let look = || {
        link_in(
            &Key::local_machine(),
            &system::program_files()?.join("Suzu"),
            id,
        )
    };
    look().unwrap_or(Link::Missing)
}

/// `folder` is where the engine is installed.
pub fn link_in(hive: &Key, folder: &Path, id: &str) -> io::Result<Link> {
    let guid = output_key(id)?;
    let effects = effects_key(guid);
    let bound = is_ours(hive.get(&effects, MODE_EFFECT)?.as_ref());
    let registered = hive.exists(&format!(r"{CLASS}\InprocServer32"))? && hive.exists(EFFECT)?;
    let whole = registered && folder.join(DLL).is_file();
    if !bound || !whole {
        // Uninstalling takes both of these away, but keeps the backup.
        let before = bound || registered;
        return Ok(if before && backup_file(folder, guid).is_file() {
            Link::Reset
        } else {
            Link::Missing
        });
    }
    let number = |value: Option<Value>| value.and_then(|v| v.as_dword()).unwrap_or(0);
    if number(hive.get(AUDIO, UNSIGNED)?) != 1 {
        return Ok(Link::Protected);
    }
    if effects_off(hive, guid)? {
        return Ok(Link::EffectsOff);
    }
    Ok(Link::Connected)
}

fn backup_file(folder: &Path, name: &str) -> PathBuf {
    folder.join("backup").join(format!("{name}.reg"))
}

fn effects_key(guid: &str) -> String {
    format!(r"{OUTPUTS}\{guid}\FxProperties")
}

fn is_ours(value: Option<&Value>) -> bool {
    let strings = value.and_then(Value::strings).unwrap_or_default();
    strings.iter().any(|text| text.eq_ignore_ascii_case(CLSID))
}

fn effects_off(hive: &Key, guid: &str) -> io::Result<bool> {
    for key in [effects_key(guid), format!(r"{OUTPUTS}\{guid}\Properties")] {
        let off = hive.get(&key, EFFECTS_OFF)?.and_then(|v| v.as_dword());
        if off.is_some_and(|off| off != 0) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Installer<'_> {
    fn backup_file(&self, name: &str) -> PathBuf {
        backup_file(&self.folder, name)
    }

    fn read_backup(&self, name: &str) -> io::Result<Option<String>> {
        match fs::read(self.backup_file(name)) {
            Ok(bytes) => backup::decode(&bytes).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn set(&self, key: &str, name: &str, to: Value) -> io::Result<Option<Step>> {
        let was = self.hive.get(key, name)?;
        Ok((was.as_ref() != Some(&to)).then(|| Step::SetValue {
            key: key.into(),
            name: name.into(),
            to,
            was,
        }))
    }

    /// Files, backups and registration. No output uses the engine after this.
    pub fn plan_install(&self, id: &str, dll: &Path, setup: &Path) -> io::Result<Vec<Step>> {
        let guid = output_key(id)?;
        self.check_output(guid)?;
        if effects_off(self.hive, guid)? {
            return stop(ENHANCEMENTS);
        }
        self.install_steps(guid, dll, setup)
    }

    fn install_steps(&self, guid: &str, dll: &Path, setup: &Path) -> io::Result<Vec<Step>> {
        let mut steps = Vec::new();
        // With both backups there, Suzu has been here before.
        if self.read_backup(guid)?.is_none() || self.read_backup("Audio")?.is_none() {
            steps.push(Step::RestorePoint);
        }
        for folder in [self.folder.clone(), self.folder.join("backup")] {
            if !folder.is_dir() {
                steps.push(Step::MakeFolder(folder));
            }
        }
        // An older backup is from before Suzu, and so the one to keep.
        for (name, key) in [
            (guid, format!(r"{OUTPUTS}\{guid}")),
            ("Audio", AUDIO.into()),
        ] {
            if self.read_backup(name)?.is_none() {
                if is_ours(self.hive.get(&effects_key(guid), MODE_EFFECT)?.as_ref()) {
                    return stop("Suzu is in use on this output, but its backup is missing");
                }
                let contents = backup::encode(&backup::export(self.hive, &key)?);
                steps.push(Step::WriteFile {
                    to: self.backup_file(name),
                    contents,
                });
            }
        }
        for (from, name) in [(dll, DLL), (setup, SETUP)] {
            if !from.is_file() {
                return stop(format!("{} is missing", from.display()));
            }
            let to = self.folder.join(name);
            if same_contents(from, &to)? {
                continue;
            }
            // Windows Audio may have the old one open.
            if name == DLL && to.exists() {
                steps.push(Step::MoveFile {
                    from: to.clone(),
                    to: self.folder.join(OLD_DLL),
                });
            }
            steps.push(Step::CopyFile {
                from: from.into(),
                to,
            });
        }
        let to = self.folder.join(RECOVER);
        if !fs::read(&to).is_ok_and(|now| now == RECOVER_SCRIPT.as_bytes()) {
            steps.push(Step::WriteFile {
                to,
                contents: RECOVER_SCRIPT.into(),
            });
        }

        let server = format!(r"{CLASS}\InprocServer32");
        let dll = self.folder.join(DLL);
        let Some(dll) = dll.to_str() else {
            return stop("the folder's name is not valid text");
        };
        let one = Value::dword(1);
        let values = [
            (CLASS, "", Value::string(NAME)),
            (&server, "", Value::string(dll)),
            (&server, "ThreadingModel", Value::string("Both")),
            (EFFECT, "FriendlyName", Value::string(NAME)),
            (EFFECT, "Copyright", Value::string("Suzu")),
            (EFFECT, "MajorVersion", one.clone()),
            (EFFECT, "MinorVersion", Value::dword(0)),
            (EFFECT, "Flags", Value::dword(15)),
            (EFFECT, "MinInputConnections", one.clone()),
            (EFFECT, "MaxInputConnections", one.clone()),
            (EFFECT, "MinOutputConnections", one.clone()),
            (EFFECT, "MaxOutputConnections", one.clone()),
            (EFFECT, "MaxInstances", Value::dword(u32::MAX)),
            (EFFECT, "NumAPOInterfaces", one),
            (
                EFFECT,
                "APOInterface0",
                Value::string("{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}"),
            ),
        ];
        let mut last = "";
        for (key, name, value) in &values {
            if *key != last && !self.hive.exists(key)? {
                steps.push(Step::CreateKey((*key).into()));
            }
            last = key;
            steps.extend(self.set(key, name, value.clone())?);
        }
        Ok(steps)
    }

    /// Installs and connects in one go, and mends whatever part of that is
    /// broken. Changes nothing that is as it should be.
    pub fn plan_repair(&self, id: &str, dll: &Path, setup: &Path) -> io::Result<Vec<Step>> {
        let guid = output_key(id)?;
        self.check_output(guid)?;
        let mut steps = self.install_steps(guid, dll, setup)?;
        for key in [effects_key(guid), format!(r"{OUTPUTS}\{guid}\Properties")] {
            let off = self.hive.get(&key, EFFECTS_OFF)?.and_then(|v| v.as_dword());
            if off.is_some_and(|off| off != 0) {
                steps.extend(self.set(&key, EFFECTS_OFF, Value::dword(0))?);
            }
        }
        steps.extend(self.connect_steps(guid)?);
        let needs_restart =
            |step: &Step| !matches!(step, Step::WriteFile { .. } | Step::MakeFolder(_));
        if steps.iter().any(needs_restart) {
            steps.push(Step::RestartAudio);
        }
        let old = self.folder.join(OLD_DLL);
        if old.exists() || steps.iter().any(|s| matches!(s, Step::MoveFile { .. })) {
            steps.push(Step::Tidy(old));
        }
        Ok(steps)
    }

    fn connect_steps(&self, guid: &str) -> io::Result<Vec<Step>> {
        let mut steps = Vec::new();
        steps.extend(self.set(AUDIO, UNSIGNED, Value::dword(1))?);
        steps.extend(self.set(&effects_key(guid), MODE_EFFECT, Value::string(CLSID))?);
        Ok(steps)
    }

    /// Makes one output use the engine. This is what can stop sound.
    pub fn plan_connect(&self, id: &str) -> io::Result<Vec<Step>> {
        let steps = self.preview_connect(id)?;
        let guid = output_key(id)?;
        if self.read_backup(guid)?.is_none() || self.read_backup("Audio")?.is_none() {
            return stop("there is no backup of this output yet. Run install first");
        }
        let server = format!(r"{CLASS}\InprocServer32");
        if !self.folder.join(DLL).is_file()
            || !self.hive.exists(&server)?
            || !self.hive.exists(EFFECT)?
        {
            return stop("the engine is not installed. Run install first");
        }
        Ok(steps)
    }

    /// What connecting would do once the engine is installed. For dry runs.
    pub fn preview_connect(&self, id: &str) -> io::Result<Vec<Step>> {
        let guid = output_key(id)?;
        self.check_output(guid)?;
        if effects_off(self.hive, guid)? {
            return stop(ENHANCEMENTS);
        }
        let mut steps = self.connect_steps(guid)?;
        if !steps.is_empty() {
            steps.push(Step::RestartAudio);
        }
        Ok(steps)
    }

    /// Refuses an output that is not in the state we know how to handle.
    fn check_output(&self, guid: &str) -> io::Result<()> {
        if self.hive.exists(EQUALIZER_APO)? {
            return stop("Equalizer APO is installed. Two EQs must not run on one output");
        }
        let key = effects_key(guid);
        if !self.hive.exists(&key)? {
            return stop(format!("this output has no key HKLM\\{key}"));
        }
        for slot in TAKEN_BY {
            let value = self.hive.get(&key, &format!("{SLOTS}{slot}"))?;
            if slot == 6 && is_ours(value.as_ref()) {
                continue;
            }
            let effects = value.as_ref().and_then(Value::strings).unwrap_or_default();
            if effects.iter().any(|effect| effect != NO_EFFECT) {
                return stop(format!(
                    "this output already has an effect in slot {slot}: {effects:?}"
                ));
            }
        }
        let modes = self.hive.get(&key, MODES)?;
        let modes = modes.as_ref().and_then(Value::strings).unwrap_or_default();
        if !modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case(DEFAULT_MODE))
        {
            return stop("this output does not allow mode effects for normal sound");
        }
        Ok(())
    }

    /// Takes the engine out of every output, and puts back what connecting changed.
    pub fn plan_disconnect(&self) -> io::Result<Vec<Step>> {
        let mut steps = Vec::new();
        let outputs = self
            .hive
            .open(OUTPUTS)?
            .map_or(Ok(Vec::new()), |key| key.keys())?;
        for guid in outputs {
            let key = effects_key(&guid);
            let value = self.hive.get(&key, MODE_EFFECT)?;
            if is_ours(value.as_ref()) {
                steps.extend(value.map(|was| Step::DeleteValue {
                    key: key.clone(),
                    name: MODE_EFFECT.into(),
                    was,
                }));
            }
            let Some(backup) = self.read_backup(&guid)? else {
                continue;
            };
            for key in [key, format!(r"{OUTPUTS}\{guid}\Properties")] {
                steps.extend(self.put_back(&backup, &key, EFFECTS_OFF)?);
            }
        }
        // Equalizer APO needs it too, so then it stays.
        if let Some(backup) = self.read_backup("Audio")?
            && !self.hive.exists(EQUALIZER_APO)?
        {
            steps.extend(self.put_back(&backup, AUDIO, UNSIGNED)?);
        }
        if !steps.is_empty() {
            steps.push(Step::RestartAudio);
        }
        Ok(steps)
    }

    /// The step that makes a number what it was in the backup, if it is not.
    fn put_back(&self, backup: &str, key: &str, name: &str) -> io::Result<Option<Step>> {
        let now = self.hive.get(key, name)?;
        match (backup::lookup(backup, key, name)?, now) {
            (Before::Missing, Some(was)) => Ok(Some(Step::DeleteValue {
                key: key.into(),
                name: name.into(),
                was,
            })),
            (Before::Number(number), _) => self.set(key, name, Value::dword(number)),
            (Before::Missing, None) | (Before::Other, _) => Ok(None),
        }
    }

    /// Takes everything out. The backups stay, for [`Self::compare`].
    pub fn plan_uninstall(&self) -> io::Result<Vec<Step>> {
        let mut steps = self.plan_disconnect()?;
        for key in [EFFECT, CLASS] {
            if self.hive.exists(key)? {
                steps.push(Step::DeleteKey(key.into()));
            }
        }
        for name in [DLL, OLD_DLL, RECOVER, SETUP] {
            let path = self.folder.join(name);
            if path.exists() {
                steps.push(Step::DeleteFile(path));
            }
        }
        Ok(steps)
    }

    /// Every difference between now and the backups.
    pub fn compare(&self) -> io::Result<Vec<String>> {
        let folder = self.folder.join("backup");
        let mut differences = Vec::new();
        let mut count = 0;
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let key = match name {
                "Audio" => AUDIO.to_owned(),
                guid => format!(r"{OUTPUTS}\{}", output_key(guid)?),
            };
            let before = backup::decode(&fs::read(&path)?)?;
            differences.extend(backup::compare(&before, &backup::export(self.hive, &key)?)?);
            count += 1;
        }
        if count == 0 {
            return stop("there is no backup to compare with");
        }
        for key in [CLASS, EFFECT] {
            if self.hive.exists(key)? {
                differences.push(format!("new: {key}"));
            }
        }
        Ok(differences)
    }

    /// Carries out the steps in order, and stops at the first that fails.
    pub fn run(&self, steps: &[Step], machine: &mut impl Machine) -> io::Result<()> {
        for step in steps {
            println!("  - {step}");
            self.run_step(step, machine).map_err(|error| {
                io::Error::new(error.kind(), format!("could not {step}\n{error}"))
            })?;
        }
        Ok(())
    }

    fn run_step(&self, step: &Step, machine: &mut impl Machine) -> io::Result<()> {
        match step {
            Step::RestorePoint => machine.create_restore_point(),
            Step::RestartAudio => machine.restart_audio(),
            Step::MakeFolder(path) => fs::create_dir(path),
            Step::CopyFile { from, to } => fs::copy(from, to).map(|_| ()),
            Step::WriteFile { to, contents } => fs::write(to, contents),
            Step::MoveFile { from, to } => patiently(|| fs::rename(from, to)),
            Step::DeleteFile(path) => delete_file(path),
            Step::Tidy(path) => {
                let _ = delete_file(path);
                Ok(())
            }
            Step::CreateKey(key) => self.hive.create(key),
            Step::DeleteKey(key) => self.hive.delete_key(key),
            Step::SetValue { key, name, to, .. } => {
                self.hive.set(key, name, to)?;
                if self.hive.get(key, name)?.as_ref() == Some(to) {
                    Ok(())
                } else {
                    stop("the value did not stay")
                }
            }
            Step::DeleteValue { key, name, .. } => self.hive.delete_value(key, name),
        }
    }
}

fn same_contents(from: &Path, to: &Path) -> io::Result<bool> {
    match fs::read(to) {
        Ok(now) => Ok(now == fs::read(from)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The audio service lets go of the DLL a moment after it restarts.
fn delete_file(path: &Path) -> io::Result<()> {
    patiently(|| fs::remove_file(path))
}

/// Tries for five seconds while another program has the file open. A virus
/// scanner does that with new files.
fn patiently(mut change: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..20 {
        match change() {
            Err(error) if is_in_use(&error) => std::thread::sleep(Duration::from_millis(250)),
            result => return result,
        }
    }
    change()
}

fn is_in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32)
}
