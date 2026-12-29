//! Restarting Windows Audio, and other things that are not the registry.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_MORE_DATA, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_System, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{GUID, HSTRING, PCWSTR, w};

const AUDIO: &str = "Audiosrv";
const WAIT: Duration = Duration::from_secs(30);

/// Whether this process has admin rights.
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: the buffer is as large as `size` says, and the token is closed
    // once, after its last use.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let buffer = Some((&raw mut elevation).cast());
        let result = GetTokenInformation(token, TokenElevation, buffer, size, &mut size);
        let _ = CloseHandle(token);
        result.is_ok() && elevation.TokenIsElevated != 0
    }
}

/// From Windows itself. Environment variables could say anything.
fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: the text is ours, is copied, and then freed once.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        Ok(PathBuf::from(path.map_err(io::Error::other)?))
    }
}

pub fn program_files() -> io::Result<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles)
}

fn system_tool(path: &str) -> io::Result<Command> {
    Ok(Command::new(known_folder(&FOLDERID_System)?.join(path)))
}

fn log_path() -> io::Result<PathBuf> {
    Ok(program_files()?.join("Suzu").join("setup.log"))
}

/// Keeps why an elevated run failed. Only administrators can write there, so
/// nobody can lead the file elsewhere.
pub fn write_log(text: &str) -> io::Result<()> {
    let path = log_path()?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)
}

/// What a run that began after `start` left behind.
pub fn read_log(start: std::time::SystemTime) -> Option<String> {
    let path = log_path().ok()?;
    let written = std::fs::metadata(&path).ok()?.modified().ok()?;
    let text = std::fs::read_to_string(path).ok()?;
    (written >= start && !text.trim().is_empty()).then_some(text)
}

/// Runs a program as administrator and waits for it. Windows asks the user
/// first. Returns its exit code, or `None` if the user said no.
pub fn run_elevated(program: &Path, arguments: &str) -> io::Result<Option<u32>> {
    let _com = crate::Com::start();
    let program = HSTRING::from(program);
    let arguments = HSTRING::from(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` has the right size and its texts are NUL-terminated and
    // outlive the call. The process handle is ours, and is closed once.
    unsafe {
        if let Err(error) = ShellExecuteExW(&mut info) {
            return if error.code() == ERROR_CANCELLED.to_hresult() {
                Ok(None)
            } else {
                Err(error.into())
            };
        }
        if info.hProcess.is_invalid() {
            return Err(io::Error::other("the installer did not start"));
        }
        let mut code = 0;
        WaitForSingleObject(info.hProcess, INFINITE);
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        result?;
        Ok(Some(code))
    }
}

/// Creates a restore point unless ours is there already: each new one can push
/// out older ones, which may be the user's own. Then makes sure that it is really there. Windows
/// does nothing, without an error, when System Restore is off.
pub fn create_restore_point() -> io::Result<()> {
    let script = "$ErrorActionPreference = 'Stop'; \
        if (Get-ComputerRestorePoint | Where-Object Description -eq 'Before Suzu engine') { exit 0 }; \
        Checkpoint-Computer -Description 'Before Suzu engine' -RestorePointType APPLICATION_INSTALL; \
        $last = Get-ComputerRestorePoint | Sort-Object SequenceNumber | Select-Object -Last 1; \
        if ($last.Description -ne 'Before Suzu engine') { exit 1 }";
    let status = system_tool(r"WindowsPowerShell\v1.0\powershell.exe")?
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            "no restore point was made. System Restore may be off",
        ))
    }
}

/// Which processes have the engine loaded, as `tasklist` tells it.
pub fn engine_processes() -> io::Result<String> {
    let output = system_tool("tasklist.exe")?
        .args(["/m", "suzu_apo.dll", "/fo", "csv", "/nh"])
        .output()?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Stopping and starting services.
pub trait Services {
    /// Running services that need this one.
    fn dependents(&self, name: &str) -> io::Result<Vec<String>>;
    /// Returns once it has stopped.
    fn stop(&mut self, name: &str) -> io::Result<()>;
    /// Returns once it runs.
    fn start(&mut self, name: &str) -> io::Result<()>;
}

/// Restarts Windows Audio and what depends on it. Whatever goes wrong, it tries
/// to start everything again, since otherwise the PC has no sound.
pub fn restart_audio(services: &mut impl Services) -> io::Result<()> {
    let dependents = services.dependents(AUDIO)?;
    let mut result = Ok(());
    for name in dependents.iter().map(String::as_str).chain([AUDIO]) {
        result = services.stop(name);
        if result.is_err() {
            break;
        }
    }
    let started = services.start(AUDIO);
    result = result.and(started);
    for name in dependents.iter().rev() {
        let started = services.start(name);
        result = result.and(started);
    }
    result
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed only here.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// The services of this PC.
pub struct Windows(Service);

impl Windows {
    pub fn connect() -> io::Result<Self> {
        // SAFETY: takes no pointers of ours.
        let manager = unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT)? };
        Ok(Self(Service(manager)))
    }

    fn open(&self, name: &str, rights: u32) -> io::Result<Service> {
        // SAFETY: the manager is open, and the name is NUL-terminated.
        Ok(Service(unsafe {
            OpenServiceW(self.0.0, &HSTRING::from(name), rights)?
        }))
    }

    fn state(service: &Service) -> io::Result<SERVICE_STATUS_CURRENT_STATE> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: the service is open, and `status` is valid for writes.
        unsafe { QueryServiceStatus(service.0, &mut status)? };
        Ok(status.dwCurrentState)
    }

    fn wait(service: &Service, name: &str, wanted: SERVICE_STATUS_CURRENT_STATE) -> io::Result<()> {
        let start = Instant::now();
        while Self::state(service)? != wanted {
            if start.elapsed() > WAIT {
                let message = format!("the service {name} did not respond in time");
                return Err(io::Error::new(io::ErrorKind::TimedOut, message));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

impl Services for Windows {
    fn dependents(&self, name: &str) -> io::Result<Vec<String>> {
        let service = self.open(name, SERVICE_ENUMERATE_DEPENDENTS)?;
        let (mut size, mut count) = (0, 0);
        // SAFETY: the first call only asks for the size. The buffer of the
        // second is that large and aligned. It begins with `count` entries,
        // whose names point into it and are copied while it lives.
        unsafe {
            match EnumDependentServicesW(service.0, SERVICE_ACTIVE, None, 0, &mut size, &mut count)
            {
                Err(error) if error.code() != ERROR_MORE_DATA.to_hresult() => {
                    return Err(error.into());
                }
                _ => {}
            }
            let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
            let first = buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>();
            EnumDependentServicesW(
                service.0,
                SERVICE_ACTIVE,
                Some(first),
                size,
                &mut size,
                &mut count,
            )?;
            let entries = std::slice::from_raw_parts(first, count as usize);
            entries
                .iter()
                .map(|entry| entry.lpServiceName.to_string().map_err(io::Error::other))
                .collect()
        }
    }

    fn stop(&mut self, name: &str) -> io::Result<()> {
        let service = self.open(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
        if Self::state(&service)? == SERVICE_STOPPED {
            return Ok(());
        }
        let mut status = SERVICE_STATUS::default();
        // SAFETY: the service is open, and `status` is valid for writes.
        unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status)? };
        Self::wait(&service, name, SERVICE_STOPPED)
    }

    fn start(&mut self, name: &str) -> io::Result<()> {
        let service = self.open(name, SERVICE_START | SERVICE_QUERY_STATUS)?;
        if Self::state(&service)? == SERVICE_RUNNING {
            return Ok(());
        }
        // SAFETY: the service is open.
        let result = unsafe { StartServiceW(service.0, None) };
        // Windows may have started it by itself, so what counts is that it runs.
        Self::wait(&service, name, SERVICE_RUNNING)
            .map_err(|late| result.err().map_or(late, Into::into))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        log: Vec<String>,
        stuck: Option<&'static str>,
    }

    impl Services for Fake {
        fn dependents(&self, name: &str) -> io::Result<Vec<String>> {
            assert_eq!(name, AUDIO);
            Ok(vec!["Realtek".into(), "Other".into()])
        }
        fn stop(&mut self, name: &str) -> io::Result<()> {
            self.log.push(format!("stop {name}"));
            if self.stuck == Some(name) {
                return Err(io::Error::other("stuck"));
            }
            Ok(())
        }
        fn start(&mut self, name: &str) -> io::Result<()> {
            self.log.push(format!("start {name}"));
            Ok(())
        }
    }

    #[test]
    fn dependents_stop_first_and_come_back() {
        let mut fake = Fake::default();
        restart_audio(&mut fake).unwrap();
        assert_eq!(
            fake.log,
            [
                "stop Realtek",
                "stop Other",
                "stop Audiosrv",
                "start Audiosrv",
                "start Other",
                "start Realtek"
            ]
        );
    }

    #[test]
    fn a_stuck_service_still_leaves_sound_running() {
        for stuck in ["Realtek", AUDIO] {
            let mut fake = Fake {
                stuck: Some(stuck),
                ..Fake::default()
            };
            assert!(restart_audio(&mut fake).is_err());
            let end = fake.log.len() - 3;
            assert_eq!(
                fake.log[end..],
                ["start Audiosrv", "start Other", "start Realtek"]
            );
        }
    }

    /// Only reads. Servers without audio have the service too.
    #[test]
    fn reading_the_real_services() {
        let windows = Windows::connect().unwrap();
        println!(
            "depend on {AUDIO}: {:?}",
            windows.dependents(AUDIO).unwrap()
        );
        let service = windows.open(AUDIO, SERVICE_QUERY_STATUS).unwrap();
        println!("state {:?}", Windows::state(&service).unwrap());
        assert!(program_files().unwrap().is_dir());
    }
}
