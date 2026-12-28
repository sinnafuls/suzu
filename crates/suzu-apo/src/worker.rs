//! The thread that reads the live file, so that the audio thread never touches
//! a file. It also tells the app what the engine is doing.

use std::fs;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use suzu_core::{Chain, EngineStatus, FILE_LIMIT, live_eq};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindCloseChangeNotification,
    FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Shell::{FOLDERID_ProgramData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::PCWSTR;

use crate::guard;
use crate::handover::{Receiver, Sender, handover};

/// Windows tells about changes at once. This is for when it does not, such as
/// while there is no folder yet.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How long the last good EQ keeps playing without a usable file. Whoever is
/// writing it may not be done.
const PATIENCE: Duration = Duration::from_secs(1);
const LOOK_AGAIN_SOON: Duration = Duration::from_millis(100);

static TEST_FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// For tests: another folder than `%ProgramData%\Suzu`. The DLL has no way in.
#[doc(hidden)]
pub fn use_folder(folder: PathBuf) {
    let _ = TEST_FOLDER.set(folder);
}

fn suzu_folder() -> io::Result<PathBuf> {
    if let Some(folder) = TEST_FOLDER.get() {
        return Ok(folder.clone());
    }
    // SAFETY: the text is ours, is copied, and then freed once.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        Ok(PathBuf::from(path.map_err(io::Error::other)?).join("Suzu"))
    }
}

/// The output that an effect works for.
#[derive(Clone)]
pub struct Output {
    /// `{guid}`, checked, since it becomes part of a file name.
    pub guid: String,
    pub sample_rate: f64,
    pub channels: u32,
}

pub fn is_guid(text: &str) -> bool {
    text.len() == 38
        && text.char_indices().all(|(i, c)| match i {
            0 => c == '{',
            37 => c == '}',
            9 | 14 | 19 | 24 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Reads the live file until it is dropped.
pub struct Worker {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Also returns the EQ to begin with, so that the first sound has it.
    pub fn start(output: Output) -> io::Result<(Self, Chain, Receiver<Chain>)> {
        let flat = Chain::flat(output.sample_rate).map_err(io::Error::other)?;
        let folder = suzu_folder()?;
        let stop = Arc::new(Event::new()?);
        let (sender, receiver) = handover(flat);
        let mut job = Job {
            file: folder.join("active.toml"),
            folder,
            output,
            flat,
            sender,
            applied: None,
            failing: None,
            error: None,
        };
        let first = match job.load() {
            Ok(Some((text, chain))) => {
                job.applied = Some(text);
                chain
            }
            Ok(None) => flat,
            Err(why) => {
                job.error = Some(why);
                flat
            }
        };
        let thread = std::thread::Builder::new().name("suzu".into()).spawn({
            let stop = stop.clone();
            move || guard((), || job.run(&stop))
        })?;
        let worker = Self {
            stop,
            thread: Some(thread),
        };
        Ok((worker, first, receiver))
    }
}

impl Drop for Worker {
    /// Waits for the thread: its code goes away with the DLL.
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Job {
    folder: PathBuf,
    file: PathBuf,
    output: Output,
    flat: Chain,
    sender: Sender<Chain>,
    /// The text of the file that is playing. `None` for Flat for want of one.
    applied: Option<String>,
    /// Since when the file has been unusable, while its last EQ still plays.
    failing: Option<Instant>,
    error: Option<String>,
}

impl Job {
    /// `None` when the file says what is playing already.
    fn load(&self) -> Result<Option<(String, Chain)>, String> {
        guard(Err("internal error".into()), || {
            let text = read(&self.file)?;
            if self.applied.as_ref() == Some(&text) {
                return Ok(None);
            }
            let eq = live_eq(&text, &self.output.guid).map_err(|e| e.to_string())?;
            let chain = Chain::design(&eq, self.output.sample_rate).map_err(|e| e.to_string())?;
            Ok(Some((text, chain)))
        })
    }

    fn update(&mut self) {
        match self.load() {
            Ok(new) => {
                self.failing = None;
                self.error = None;
                if let Some((text, chain)) = new {
                    self.sender.send(chain);
                    self.applied = Some(text);
                }
            }
            Err(why) if self.applied.is_none() => self.error = Some(why),
            Err(why) => {
                let since = *self.failing.get_or_insert_with(Instant::now);
                if since.elapsed() >= PATIENCE {
                    self.sender.send(self.flat);
                    self.applied = None;
                    self.failing = None;
                    self.error = Some(why);
                }
            }
        }
    }

    fn run(mut self, stop: &Event) {
        let mut status = Status::start(&self.folder, &self.output);
        let mut changes = Changes::watch(&self.folder);
        // It may have changed since it was first read.
        self.update();
        loop {
            status.tell(self.error.as_deref());
            let timeout = if self.failing.is_some() {
                LOOK_AGAIN_SOON
            } else {
                LOOK_AGAIN
            };
            match wait(stop, changes.as_ref(), timeout) {
                Wake::Stop => return,
                Wake::Changed => {
                    if !changes.as_ref().is_some_and(Changes::again) {
                        changes = None;
                    }
                }
                Wake::Timeout => {
                    if changes.is_none() || self.applied.is_none() {
                        changes = Changes::watch(&self.folder);
                    }
                }
            }
            self.update();
        }
    }
}

fn read(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(FILE_LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "there is no active.toml".into(),
            kind => format!("active.toml cannot be read: {kind}"),
        })?;
    String::from_utf8(bytes).map_err(|_| "active.toml is not text".into())
}

/// Outputs with an effect running, each once per effect. Windows may start the
/// next effect of an output before it stops the last one.
static RUNNING: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Status {
    folder: PathBuf,
    path: PathBuf,
    now: EngineStatus,
    told: Option<EngineStatus>,
}

impl Status {
    fn start(folder: &Path, output: &Output) -> Self {
        let guid = output.guid.to_ascii_lowercase();
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.push(guid.clone());
        Self {
            folder: folder.into(),
            path: folder.join(format!("status-{guid}.toml")),
            now: EngineStatus {
                version: env!("CARGO_PKG_VERSION").into(),
                running: true,
                process: std::process::id(),
                sample_rate: output.sample_rate,
                channels: output.channels,
                loaded: SystemTime::UNIX_EPOCH
                    .elapsed()
                    .map_or(0, |time| time.as_secs()),
                error: None,
            },
            told: None,
        }
    }

    /// Writes the file if it is news. The EQ works without it, so when that
    /// fails it is only tried again later.
    fn tell(&mut self, error: Option<&str>) {
        self.now.error = error.map(|text| text.chars().take(200).collect());
        // The app makes the folder, with the right owner.
        if self.told.as_ref() == Some(&self.now) || !self.folder.is_dir() {
            return;
        }
        let Ok(text) = toml::to_string(&self.now) else {
            return;
        };
        let id = std::thread::current().id();
        let temp = self
            .path
            .with_extension(format!("{}-{id:?}.tmp", self.now.process));
        if fs::write(&temp, text)
            .and_then(|()| fs::rename(&temp, &self.path))
            .is_ok()
        {
            self.told = Some(self.now.clone());
        } else {
            let _ = fs::remove_file(&temp);
        }
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(guid) = self.path.file_stem().and_then(|s| s.to_str()) else {
            return;
        };
        let guid = guid.trim_start_matches("status-");
        if let Some(index) = running.iter().position(|one| one == guid) {
            running.swap_remove(index);
        }
        if !running.iter().any(|one| one == guid) {
            self.now.running = false;
            let error = self.now.error.take();
            self.tell(error.as_deref());
        }
    }
}

struct Event(HANDLE);

// SAFETY: Windows allows an event to be used from any thread.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Event {
    /// Once set, it stays set.
    fn new() -> io::Result<Self> {
        // SAFETY: takes no pointers of ours.
        Ok(Self(unsafe { CreateEventW(None, true, false, None)? }))
    }

    fn set(&self) {
        // SAFETY: the handle is open until `self` drops.
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Windows' word that something in a folder has changed.
struct Changes(HANDLE);

impl Changes {
    fn watch(folder: &Path) -> Option<Self> {
        let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
        // SAFETY: `path` is NUL-terminated and outlives the call.
        let handle = unsafe { FindFirstChangeNotificationW(PCWSTR(path.as_ptr()), false, what) };
        handle.ok().map(Self)
    }

    fn again(&self) -> bool {
        // SAFETY: the handle is open until `self` drops.
        unsafe { FindNextChangeNotification(self.0) }.is_ok()
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed only here.
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

enum Wake {
    Stop,
    Changed,
    Timeout,
}

fn wait(stop: &Event, changes: Option<&Changes>, timeout: Duration) -> Wake {
    let handles = [stop.0, changes.map_or(stop.0, |c| c.0)];
    let count = 1 + usize::from(changes.is_some());
    // SAFETY: the handles are open for as long as the borrows last.
    let result =
        unsafe { WaitForMultipleObjects(&handles[..count], false, timeout.as_millis() as u32) };
    if result == WAIT_OBJECT_0 {
        Wake::Stop
    } else if result.0 == WAIT_OBJECT_0.0 + 1 {
        Wake::Changed
    } else {
        if result != windows::Win32::Foundation::WAIT_TIMEOUT {
            // Should never happen. Without a pause it would use a whole core.
            std::thread::sleep(timeout);
        }
        Wake::Timeout
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_one_the_app_uses() {
        let folder = PathBuf::from(std::env::var_os("ProgramData").unwrap()).join("Suzu");
        assert_eq!(suzu_folder().unwrap(), folder);
    }

    #[test]
    fn only_a_guid_gets_into_a_file_name() {
        assert!(is_guid("{40566B93-91E8-4EED-A9A0-80BBD1E9528A}"));
        for bad in [
            "",
            "40566B93-91E8-4EED-A9A0-80BBD1E9528A",
            r"{..\..\..\x-0000-0000-0000-000000000000}",
            "{40566B93-91E8-4EED-A9A0-80BBD1E9528ü}",
        ] {
            assert!(!is_guid(bad), "{bad}");
        }
    }
}
