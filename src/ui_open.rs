//! Pages and folders outside the app, opened as the person who sits here. The app itself may run as root (sudo, pkexec) and on
//! Windows always runs as administrator: a browser started by it would have the same rights, and none of the person's log-ins.

use super::*;

/// A page in the person's browser.
pub(super) fn web(url: &'static str, cx: &mut App) {
    #[cfg(unix)]
    if as_root() {
        return as_person(url.into());
    }
    #[cfg(windows)]
    {
        let _ = &cx;
        std::thread::spawn(move || win_web(url));
        return;
    }
    #[allow(unreachable_code)]
    cx.open_url(url)
}

#[cfg(windows)]
pub(super) fn win_web(url: &str) {
    let ok = win_as_person(url);
    log::line(&format!("page opened as the person: {ok}"));
    if !ok {
        // The desktop's own Explorer gets it, and that isn't an administrator.
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
}

/// The folder the log is in, with the log marked where the system can.
pub(super) fn log_file() {
    #[cfg(unix)]
    if as_root() {
        if let Some(d) = log::path().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            as_person(d.into());
        }
        return;
    }
    log::show()
}

pub(super) fn folder(p: &std::path::Path) {
    #[cfg(unix)]
    if as_root() {
        return as_person(p.into());
    }
    log::open_folder(p)
}

#[cfg(unix)]
fn as_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// Who started the app with sudo or pkexec: (uid, gid, name, home).
#[cfg(target_os = "linux")]
fn person() -> Option<(u32, u32, String, String)> {
    let uid: u32 = ["SUDO_UID", "PKEXEC_UID"].iter().find_map(|k| std::env::var(k).ok()?.parse().ok()).filter(|u| *u != 0)?;
    let text = |p: *const libc::c_char| unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned();
    // (only this place asks, from the window's thread)
    let p = unsafe { libc::getpwuid(uid).as_ref()? };
    Some((uid, p.pw_gid, text(p.pw_name), text(p.pw_dir)))
}

/// xdg-open with that person's rights, home and desktop session. Nobody known (a root login): nothing is started as root,
/// and the address is on the screen.
#[cfg(target_os = "linux")]
fn as_person(what: std::ffi::OsString) {
    use std::os::unix::process::CommandExt;
    let Some((uid, gid, name, home)) = person() else {
        return log::line("not opened: this is root, and nobody's name is known");
    };
    let run = format!("/run/user/{uid}");
    let mut c = std::process::Command::new("xdg-open");
    c.arg(what).uid(uid).gid(gid).current_dir("/").env("HOME", home).env("USER", &name).env("LOGNAME", &name);
    for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "SUDO_UID", "SUDO_GID", "SUDO_USER", "SUDO_COMMAND", "PKEXEC_UID"] {
        c.env_remove(k);
    }
    if std::path::Path::new(&run).is_dir() {
        c.env("XDG_RUNTIME_DIR", &run).env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={run}/bus"));
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::path::Path::new(&run).join("wayland-0").exists() {
            c.env("WAYLAND_DISPLAY", "wayland-0");
        }
    }
    c.stdin(std::process::Stdio::null());
    std::thread::spawn(move || match c.status() {
        Ok(s) => log::line(&format!("opened as the person, not as root: {s}")),
        Err(e) => log::line(&format!("not opened: {e}")),
    });
}

/// The same on a Mac: the person is whoever's desktop this is (the console's owner).
#[cfg(target_os = "macos")]
fn as_person(what: std::ffi::OsString) {
    use std::os::unix::fs::MetadataExt;
    let Some(uid) = std::fs::metadata("/dev/console").ok().map(|m| m.uid()).filter(|u| *u != 0) else {
        return log::line("not opened: this is root, and nobody is at the desktop");
    };
    let mut c = std::process::Command::new("/bin/launchctl");
    c.arg("asuser").arg(uid.to_string()).args(["/usr/bin/sudo", "-u", &format!("#{uid}"), "/usr/bin/open"]).arg(what).current_dir("/");
    c.stdin(std::process::Stdio::null());
    std::thread::spawn(move || match c.status() {
        Ok(s) => log::line(&format!("opened as the person, not as root: {s}")),
        Err(e) => log::line(&format!("not opened: {e}")),
    });
}

/// With the rights of the desktop (Explorer runs as the person who is logged in, not as administrator).
#[cfg(windows)]
fn win_as_person(url: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut line: Vec<u16> = format!("\"{root}\\System32\\rundll32.exe\" url.dll,FileProtocolHandler {url}").encode_utf16().chain([0]).collect();
    unsafe {
        let desk = GetShellWindow();
        let mut pid = 0;
        if desk.is_null() || GetWindowThreadProcessId(desk, &mut pid) == 0 {
            return false;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return false;
        }
        let (mut its, mut ours) = (std::ptr::null_mut(), std::ptr::null_mut());
        let mut ok = OpenProcessToken(proc, TOKEN_DUPLICATE, &mut its) != 0;
        CloseHandle(proc);
        if !ok {
            return false;
        }
        let rights = TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        ok = DuplicateTokenEx(its, rights, std::ptr::null(), SecurityImpersonation, TokenPrimary, &mut ours) != 0;
        CloseHandle(its);
        if !ok {
            return false;
        }
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..std::mem::zeroed() };
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        ok = CreateProcessWithTokenW(ours, 0, std::ptr::null(), line.as_mut_ptr(), 0, std::ptr::null(), std::ptr::null(), &si, &mut pi) != 0;
        CloseHandle(ours);
        if ok {
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        ok
    }
}
