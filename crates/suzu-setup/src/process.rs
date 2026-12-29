//! What lets the window and the tray, two processes, work together.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, HWND, LPARAM,
    WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    ReleaseMutex, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowExW, GetMessageW, GetSystemMetrics, IsIconic, IsWindowVisible, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SM_CXSMICON, SW_RESTORE, SetForegroundWindow,
    ShowWindow, TranslateMessage, WM_APP,
};
use windows::core::{HSTRING, PCWSTR};

const LOCK_WAIT_MS: u32 = 2_000;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful call and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn mutex(name: &str) -> io::Result<(Handle, bool)> {
    let name = HSTRING::from(format!("Local\\{name}"));
    // SAFETY: `name` is NUL-terminated and outlives the call. The last error is
    // read before anything else can change it.
    unsafe {
        let handle = CreateMutexW(None, false, &name)?;
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        Ok((Handle(handle), existed))
    }
}

/// Held while changing files that the window and the tray share.
pub struct Lock(Handle);

impl Lock {
    /// Waits for the other process, but not for ever.
    pub fn take(name: &str) -> io::Result<Self> {
        let (handle, _) = mutex(name)?;
        // SAFETY: the handle is a live mutex.
        let result = unsafe { WaitForSingleObject(handle.0, LOCK_WAIT_MS) };
        // Abandoned means the other process died while holding it. Files are
        // replaced whole, so what it left behind is still sound.
        if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
            Ok(Self(handle))
        } else {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Suzu's files are in use",
            ))
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex, since `Lock` holds a raw handle
        // and so cannot be sent to another thread.
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

/// Marks this process as the only one of its kind while it lives.
pub struct Instance(#[expect(dead_code, reason = "keeps the mutex open")] Handle);

impl Instance {
    /// `None` when there is one already.
    pub fn claim(name: &str) -> io::Result<Option<Self>> {
        let (handle, existed) = mutex(name)?;
        Ok((!existed).then_some(Self(handle)))
    }

    /// Shows that Suzu runs, however many of it there are.
    pub fn mark(name: &str) -> io::Result<Self> {
        mutex(name).map(|(handle, _)| Self(handle))
    }

    pub fn is_running(name: &str) -> bool {
        matches!(mutex(name), Ok((_, true)))
    }
}

/// Brings a visible window with this exact title and class forward. Returns
/// whether there is one: Windows may only flash it while the user is typing.
pub fn show_window(class: &str, title: &str) -> bool {
    let (class, title) = (HSTRING::from(class), HSTRING::from(title));
    let mut last = None;
    // SAFETY: both strings are NUL-terminated and outlive the calls. A window
    // that closes meanwhile only makes them fail.
    unsafe {
        while let Ok(window) = FindWindowExW(None, last, &class, &title) {
            if IsWindowVisible(window).as_bool() {
                bring_forward(window);
                return true;
            }
            last = Some(window);
        }
    }
    false
}

/// # Safety
/// None beyond a window handle that may be stale.
unsafe fn bring_forward(window: HWND) {
    // SAFETY: these fail harmlessly for a window that is gone.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// Whether a process with this ID runs now, also one of another account.
pub fn exists(process: u32) -> bool {
    // SAFETY: the call takes no pointer. A handle it gives is closed by `Handle`.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) } {
        Ok(handle) => {
            drop(Handle(handle));
            true
        }
        // Only an ID that is not in use is "invalid". Others are off limits.
        Err(error) => error.code() != ERROR_INVALID_PARAMETER.to_hresult(),
    }
}

/// Calls `changed` on a thread of its own after files in `folder` change. The
/// thread sleeps in between and lives as long as the process.
pub fn watch(folder: &Path, changed: impl Fn() + Send + 'static) -> io::Result<()> {
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let handle = unsafe { FindFirstChangeNotificationW(PCWSTR(path.as_ptr()), false, what) }?;
    // `HANDLE` is a pointer, which threads cannot be given. Its value can be.
    let handle = handle.0 as usize;
    std::thread::Builder::new()
        .name("watcher".into())
        .spawn(move || {
            let handle = HANDLE(handle as *mut _);
            loop {
                // SAFETY: only this thread uses the handle, and never closes it.
                unsafe {
                    if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0
                        || FindNextChangeNotification(handle).is_err()
                    {
                        return;
                    }
                }
                changed();
            }
        })?;
    Ok(())
}

/// Asks Windows not to stretch this process's icon and menu on scaled displays.
/// Returns how wide a small icon should be. Call it before showing anything.
pub fn sharp_icons() -> u32 {
    // SAFETY: neither call takes a pointer. The first fails if it is too late.
    let size = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetSystemMetrics(SM_CXSMICON)
    };
    u32::try_from(size).unwrap_or(0).clamp(16, 256)
}

/// Wakes [`run_messages`] from any thread.
#[derive(Clone, Copy)]
pub struct Waker(u32);

impl Waker {
    /// For the calling thread, which must run [`run_messages`] later.
    pub fn new() -> Self {
        let mut message = MSG::default();
        // SAFETY: `message` is valid for writes. Peeking makes Windows create
        // the queue, so that no wake is lost before the loop starts.
        unsafe {
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            Self(GetCurrentThreadId())
        }
    }

    pub fn wake(self) {
        // SAFETY: carries no pointers. It fails if the thread has ended.
        let _ = unsafe { PostThreadMessageW(self.0, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

impl Default for Waker {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs this thread's windows, such as a tray icon. Calls `after` once each
/// message is handled, and returns when it says `false` or Windows shuts down.
pub fn run_messages(mut after: impl FnMut() -> bool) {
    let mut message = MSG::default();
    // SAFETY: `message` is valid for writes and only read after it is filled.
    unsafe {
        // Zero is the end, and -1 an error that would only repeat.
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
            if !after() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn name(what: &str) -> String {
        format!("suzu-test-{what}-{}", std::process::id())
    }

    #[test]
    fn a_mark_lasts_until_the_last_one_ends() {
        let name = name("mark");
        let window = Instance::mark(&name).unwrap();
        let tray = Instance::mark(&name).unwrap();
        drop(window);
        assert!(Instance::is_running(&name));
        drop(tray);
        assert!(!Instance::is_running(&name));
    }

    #[test]
    fn a_lock_keeps_others_out_until_it_drops() {
        let name = name("lock");
        let lock = Lock::take(&name).unwrap();
        let (sender, receiver) = channel();
        let other = name.clone();
        let thread = std::thread::spawn(move || {
            let _lock = Lock::take(&other).unwrap();
            sender.send(()).unwrap();
        });
        assert!(receiver.recv_timeout(Duration::from_millis(200)).is_err());
        drop(lock);
        receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn only_one_instance() {
        let name = name("instance");
        assert!(!Instance::is_running(&name));
        let first = Instance::claim(&name).unwrap();
        assert!(first.is_some() && Instance::is_running(&name));
        assert!(Instance::claim(&name).unwrap().is_none());
        drop(first);
        assert!(!Instance::is_running(&name));
    }

    #[test]
    fn watching_a_folder() {
        let folder = std::env::temp_dir().join(name("watch"));
        std::fs::create_dir_all(&folder).unwrap();
        let (sender, receiver) = channel();
        watch(&folder, move || {
            let _ = sender.send(());
        })
        .unwrap();
        assert!(receiver.recv_timeout(Duration::from_millis(200)).is_err());
        std::fs::write(folder.join("a"), "1").unwrap();
        receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn waking_the_message_loop() {
        let waker = Waker::new();
        std::thread::spawn(move || {
            waker.wake();
            waker.wake();
        });
        let mut count = 0;
        run_messages(|| {
            count += 1;
            count < 2
        });
        assert_eq!(count, 2);
    }
}
