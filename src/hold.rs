//! Keeps an OS write going to its end. From the first erase until the calculator has checked the last packet it has
//! no OS that starts, so nothing on this computer may stop the write: not a second copy of this app, not the
//! computer going to sleep, not Ctrl-C or a closed terminal or a logout, not the window crashing.

use crate::log;
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

// ------------------------------------------------------------ one job at a time

/// Held for as long as this process talks to the calculator's flasher. The system lets go of it if the process dies.
pub struct One {
    #[cfg(target_os = "linux")]
    _sock: Option<std::os::unix::net::UnixListener>,
    #[cfg(target_os = "macos")]
    _file: Option<std::fs::File>,
    #[cfg(windows)]
    h: windows_sys::Win32::Foundation::HANDLE,
}

/// None: another Casio Unlocked on this computer is in the middle of a job. Two of them on one calculator mix their
/// packets, which stopped a write half way once (9 Dec).
#[cfg(target_os = "linux")]
pub fn one() -> Option<One> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    // An abstract socket: the same for root (the helper) and any user, and there's no file to be left behind.
    match SocketAddr::from_abstract_name(b"casio-unlocked-flash").and_then(|a| UnixListener::bind_addr(&a)) {
        Ok(s) => Some(One { _sock: Some(s) }),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => None,
        Err(e) => {
            log::line(&format!("no lock against a second copy: {e}"));
            Some(One { _sock: None })
        }
    }
}

/// A Mac has no abstract sockets: a lock on a file every user can open, let go of when the process ends. The file stays.
#[cfg(target_os = "macos")]
pub fn one() -> Option<One> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o666).custom_flags(libc::O_NOFOLLOW).open("/private/tmp/casio-unlocked-flash.lock");
    match f {
        Ok(f) => {
            // Left by one user, locked by the next (the app with permission is root).
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o666));
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Some(One { _file: Some(f) });
            }
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::WouldBlock {
                return None;
            }
            log::line(&format!("no lock against a second copy: {e}"));
        }
        Err(e) => log::line(&format!("no lock against a second copy: {e}")),
    }
    Some(One { _file: None })
}

#[cfg(windows)]
pub fn one() -> Option<One> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = crate::spt::wide("Global\\CasioUnlockedFlash");
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        let e = GetLastError();
        if h.is_null() {
            log::line(&format!("no lock against a second copy: Windows error {e}"));
        } else if e == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(One { h })
    }
}

#[cfg(windows)]
impl Drop for One {
    fn drop(&mut self) {
        if !self.h.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.h) };
        }
    }
}

// ------------------------------------------------------------ no sleep

/// The computer doesn't go to sleep by itself while this lives.
pub struct Awake {
    #[cfg(unix)]
    child: Option<std::process::Child>,
}

/// Linux: systemd-inhibit holds the lock for as long as `cat` runs, which is until its stdin closes: when this is
/// dropped, or when the process dies. Without systemd the write goes on unprotected, as before.
#[cfg(target_os = "linux")]
pub fn awake() -> Awake {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let child = Command::new("systemd-inhibit")
        .args(["--what=sleep:shutdown:idle:handle-lid-switch", "--mode=block", "--who=Casio Unlocked"])
        .args(["--why=Writing the calculator's OS", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    if let Err(e) = &child {
        log::line(&format!("can't keep the computer awake: {e}"));
    }
    Awake { child: child.ok() }
}

/// Mac: caffeinate, until this is dropped or the process dies (-w).
#[cfg(target_os = "macos")]
pub fn awake() -> Awake {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let child = Command::new("/usr/bin/caffeinate")
        .args(["-i", "-s", "-w", &std::process::id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    if let Err(e) = &child {
        log::line(&format!("can't keep the computer awake: {e}"));
    }
    Awake { child: child.ok() }
}

#[cfg(unix)]
impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            drop(c.stdin.take());
            #[cfg(target_os = "macos")]
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(windows)]
pub fn awake() -> Awake {
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    Awake {}
}

#[cfg(windows)]
impl Drop for Awake {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Power::{ES_CONTINUOUS, SetThreadExecutionState};
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

// ------------------------------------------------------------ the write itself

/// The thread that is writing, if one is.
static WRITER: Mutex<Option<ThreadId>> = Mutex::new(None);
static ENDED: Condvar = Condvar::new();

/// From the first erase to the end of the job.
pub struct Writing(());

/// Ctrl-C, a closed terminal, Ctrl-Z, a logout, and the signal pkexec asks for when the window dies.
#[cfg(unix)]
const SIGNALS: [libc::c_int; 5] = [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT, libc::SIGTSTP];

pub fn writing() -> Writing {
    #[cfg(unix)]
    for s in SIGNALS {
        unsafe { libc::signal(s, libc::SIG_IGN) };
    }
    *WRITER.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
    Writing(())
}

impl Drop for Writing {
    fn drop(&mut self) {
        *WRITER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ENDED.notify_all();
        #[cfg(unix)]
        for s in SIGNALS {
            unsafe { libc::signal(s, libc::SIG_DFL) };
        }
    }
}

/// For the panic hook. On Windows the write runs inside the window's process: a crash anywhere else in it waits
/// here until the write is over, and only then takes the process down.
pub fn wait_for_write() {
    let mut w = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if w.is_none() || *w == Some(std::thread::current().id()) {
        return;
    }
    log::line("the app failed in the middle of a write: finishing the write first");
    while w.is_some() {
        w = ENDED.wait_timeout(w, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
    }
    log::line("the write is over");
}
