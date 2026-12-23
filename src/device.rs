//! Platform glue: which mode the calc is in, and running the flash job with the rights it needs.

use crate::job::{self, Job, Msg, Why};
use crate::link::{self, UpFail, UpMsg};
use crate::log;
use crate::payload::{self, Action};
use crate::proto::{self, Event, Fail, Stage};
use std::sync::mpsc;

#[derive(Clone, Debug, PartialEq)]
pub enum Usb {
    None,
    /// 07cf:6101/6102: OS Update mode (also the flasher and the OS ERROR screen).
    Update,
    /// 07cf:6103: USB Flash (storage) mode.
    Storage,
    /// An add-in built on the CG100+ base (CG100+ itself) is open with the cable in: gint's link, also
    /// 07cf:6102, but with a vendor interface (ff/77) instead of storage.
    Link,
    Other(String),
}

pub fn usb() -> Usb {
    #[cfg(target_os = "linux")]
    let (pids, link) = (crate::sg::casio_products(), crate::usbfs::find().is_some());
    #[cfg(windows)]
    let (pids, link) = (crate::spt::casio_products(), crate::spt::link_present());
    #[cfg(target_os = "macos")]
    let (pids, link) = (crate::mac::casio_products(), false);
    classify(&pids, link)
}

/// Which mode, from the CASIO product IDs on USB and whether one of them is an add-in link.
pub fn classify(pids: &[String], link: bool) -> Usb {
    let pids: Vec<String> = pids.iter().map(|p| p.to_ascii_lowercase()).collect();
    if link {
        Usb::Link
    } else if pids.iter().any(|p| p == "6101" || p == "6102") {
        Usb::Update
    } else if pids.iter().any(|p| p == "6103") {
        Usb::Storage
    } else if let Some(p) = pids.first() {
        Usb::Other(p.clone())
    } else {
        Usb::None
    }
}

fn open_failed(f: Fail) -> Msg {
    match f {
        Fail::Refused(_) => Msg::Failed(Why::WrongMode, f.to_string()),
        _ => Msg::Failed(Why::Before, f.to_string()),
    }
}

#[cfg(target_os = "linux")]
fn open() -> proto::R<crate::sg::SgTransport> {
    crate::sg::SgTransport::open()
}

#[cfg(windows)]
fn open() -> proto::R<crate::spt::SptTransport> {
    crate::spt::SptTransport::open()
}

#[cfg(target_os = "macos")]
fn open() -> proto::R<crate::mac::MacTransport> {
    crate::mac::MacTransport::open()
}

/// The calc's USB identity, to tell when it has stopped coming and going.
fn calc_id() -> Option<String> {
    #[cfg(windows)]
    return crate::spt::find_calc().map(|(_, id)| id);
    #[cfg(target_os = "linux")]
    return crate::sg::find_calc().map(|(p, pid, dev)| format!("{p} {pid} {dev}"));
    #[cfg(target_os = "macos")]
    return crate::mac::find_casio_bsd_node().map(|(p, pid)| format!("{p} {pid}"));
}

/// Waits until the same calc has been on USB for 2.5 s (it drops off and comes back after a failed
/// try, sometimes running the flasher). False if that doesn't happen within 20 s.
fn settle() -> bool {
    use std::time::{Duration, Instant};
    std::thread::sleep(Duration::from_secs(1));
    let t0 = Instant::now();
    let mut seen: Option<(String, Instant)> = None;
    while t0.elapsed() < Duration::from_secs(20) {
        match (calc_id(), &seen) {
            (Some(id), Some((was, since))) if *was == id => {
                if since.elapsed() >= Duration::from_millis(2500) {
                    return true;
                }
            }
            (Some(id), _) => seen = Some((id, Instant::now())),
            (None, _) => seen = None,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Opens the calc and runs the flash, trying again by itself (up to 3 more times) when a try fails
/// before anything was written. From the install logs (3-4 Dec), every such failure cleared on a manual
/// retry: Windows error 55 when Jailbreak is pressed while the calc is still settling on USB or drops
/// mid-upload, then a calc left half way, which answers the flasher's last packet with a plain ACK and
/// comes back running the flasher (stage_info now carries on from there). Never retries once the OS
/// write has started, a refusal, the OS ERROR screen or the wrong USB mode.
///
/// The last two tries don't ask the calc about its storage: if that question is what went wrong, the write
/// falls back to the drive size seen in USB Flash mode, or asks for USB Flash mode (layout::decide).
fn flash_retrying(job: Job, send: &mut dyn FnMut(Msg)) {
    const TRIES: u32 = 4;
    for n in 1..=TRIES {
        let mut held = None;
        let mut keep = |m: Msg| match m {
            Msg::Failed(Why::Before, _) if n < TRIES => held = Some(m),
            m => send(m),
        };
        match open() {
            Ok(mut tr) => job::flash(&mut tr, job, n <= TRIES - 2, &mut keep),
            Err(f) => keep(open_failed(f)),
        }
        let Some(Msg::Failed(why, text)) = held else { return };
        log::line(&format!("try {n} of {TRIES} stopped before writing ({text}); trying again once the calc settles"));
        send(Msg::Ev(Event::Status(format!("nothing was written ({text}); trying again ({}/{TRIES})", n + 1))));
        if !settle() {
            log::line("the calc didn't stay on USB for 2.5 s within 20 s; giving up");
            return send(Msg::Failed(why, text));
        }
    }
}

/// Can this process write to a calculator in OS Update mode? macOS refuses the USB claim unless it's root
/// (log, 22 Dec: "claim: Access denied" on every try). Linux asks for the password itself when it writes.
pub fn can_write() -> bool {
    #[cfg(target_os = "macos")]
    return unsafe { libc::geteuid() } == 0;
    #[cfg(not(target_os = "macos"))]
    return true;
}

/// The shell line that starts `exe` in the background and fails unless it's still running 2 s later.
/// HOME and USER stay the person's own, so backups go to their Documents.
#[cfg(unix)]
pub fn reopen_line(exe: &str, home: &str, user: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    format!("HOME={} USER={} {} </dev/null >/dev/null 2>&1 & p=$!; sleep 2; kill -0 $p", q(home), q(user), q(exe))
}

/// Opens this app again as root through the Mac's own password prompt; the app never sees the password.
/// Ok once the new one runs.
pub fn reopen_as_admin() -> mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = mpsc::channel();
    #[cfg(not(target_os = "macos"))]
    let _ = tx.send(Err("only needed on a Mac".into()));
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let run = || -> Result<(), String> {
            let exe = std::env::current_exe().map_err(|e| format!("can't find this app's own file: {e}"))?;
            let var = |k: &str| std::env::var(k).unwrap_or_default();
            let o = std::process::Command::new("/usr/bin/osascript")
                .args(["-e", "on run argv"])
                .args(["-e", "do shell script (item 1 of argv) with prompt \"Casio Unlocked needs permission to write to the calculator.\" with administrator privileges"])
                .args(["-e", "end run", "--"])
                .arg(reopen_line(&exe.to_string_lossy(), &var("HOME"), &var("USER")))
                .output()
                .map_err(|e| format!("the password prompt didn't open ({e})"))?;
            let err = String::from_utf8_lossy(&o.stderr);
            if o.status.success() {
                Ok(())
            } else if err.contains("-128") {
                Err("the password prompt was cancelled".into())
            } else {
                Err(format!("the app didn't start with permission ({})", err.trim()))
            }
        };
        let _ = tx.send(run());
    });
    rx
}

/// Starts the flash. Messages arrive on the receiver; the last one is Done or Failed.
pub fn start_flash(job: Job) -> mpsc::Receiver<Msg> {
    let (tx, rx) = mpsc::channel();
    #[cfg(windows)]
    std::thread::spawn(move || {
        flash_retrying(job, &mut |m| {
            let _ = tx.send(m);
        })
    });
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || linux_helper(&job.arg(), tx));
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let _guard = Uninterrupted::start();
        flash_retrying(job, &mut |m| {
            let _ = tx.send(m);
        })
    });
    rx
}

/// While a write runs on a Mac: the Mac stays awake, and Ctrl-C in, or closing, the Terminal window the app was
/// started from doesn't end it halfway. Every wait in the write has a time limit, so it still ends by itself.
#[cfg(target_os = "macos")]
struct Uninterrupted {
    awake: Option<std::process::Child>,
    was: Vec<(i32, libc::sighandler_t)>,
}

#[cfg(target_os = "macos")]
impl Uninterrupted {
    fn start() -> Uninterrupted {
        use std::os::unix::process::CommandExt;
        let pid = std::process::id().to_string();
        // Its own process group, so a Ctrl-C meant for the app doesn't end it.
        let awake = std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-s", "-w", &pid]).process_group(0).spawn();
        if let Err(e) = &awake {
            log::line(&format!("couldn't keep the Mac awake: {e}"));
        }
        let was = [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGQUIT, libc::SIGTSTP]
            .map(|s| (s, unsafe { libc::signal(s, libc::SIG_IGN) }))
            .to_vec();
        Uninterrupted { awake: awake.ok(), was }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Uninterrupted {
    fn drop(&mut self) {
        for &(s, h) in &self.was {
            unsafe { libc::signal(s, h) };
        }
        if let Some(c) = &mut self.awake {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// What the OS ERROR rescue (proto::unstick) says when it got through: not a result of a flash.
pub const RESCUED: &str = "rescue sent";

/// Starts the OS ERROR rescue. Ends in Failed(OsError, RESCUED) when the calc took it, or Failed(Before, why).
pub fn start_rescue() -> mpsc::Receiver<Msg> {
    let (tx, rx) = mpsc::channel();
    #[cfg(windows)]
    std::thread::spawn(move || {
        let _ = tx.send(rescue());
    });
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || linux_helper("rescue", tx));
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let _ = tx.send(rescue());
    });
    rx
}

fn rescue() -> Msg {
    let r = open().and_then(|mut tr| proto::unstick(&mut tr));
    log::line(&format!("rescue: {r:?}"));
    match r {
        Ok(()) => Msg::Failed(Why::OsError, RESCUED.into()),
        Err(f) => Msg::Failed(Why::Before, f.to_string()),
    }
}

/// Runs `self --helper <arg>` (through pkexec unless `direct`) and hands each stdout line to `on_line`,
/// which returns true for a final result. Returns (got a result, exit status), or Err if it didn't start.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run_helper(arg: &str, direct: bool, on_line: &mut dyn FnMut(&str) -> bool) -> Result<(bool, Option<i32>), String> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = if direct {
        Command::new(&exe)
    } else {
        let mut c = Command::new("pkexec");
        c.arg(&exe);
        c
    };
    log::line(&format!("starting the helper for {arg} ({})", if direct { "direct" } else { "pkexec" }));
    cmd.args(["--helper", arg]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("can't start pkexec: {e}"))?;
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for l in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                log::line(&format!("helper stderr: {l}"));
            }
        });
    }
    let mut finished = false;
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if let Some(n) = line.strip_prefix("note ") {
            log::line(n);
        } else {
            finished |= on_line(&line);
        }
    }
    let status = child.wait().ok().and_then(|s| s.code());
    log::line(&format!("helper exited: {status:?}"));
    Ok((finished, status))
}

#[cfg(target_os = "linux")]
fn linux_helper(arg: &str, tx: mpsc::Sender<Msg>) {
    // Root already, or the sg node is ours (udev rule): no password needed.
    let direct = unsafe { libc::geteuid() } == 0
        || crate::sg::find_calc().is_some_and(|(p, _, _)| {
            let c = std::ffi::CString::new(p).unwrap();
            unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
        });
    let mut on_line = |line: &str| {
        if let Some(m) = Msg::parse(line) {
            let end = matches!(m, Msg::Done(..) | Msg::Failed(..));
            let _ = tx.send(m);
            end
        } else {
            log::line(&format!("helper: {line}"));
            false
        }
    };
    let (finished, status) = match run_helper(arg, direct, &mut on_line) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(Msg::Failed(Why::Before, e));
            return;
        }
    };
    if !finished {
        let m = match status {
            Some(126) | Some(127) => Msg::Failed(Why::NoAuth, "password prompt cancelled".into()),
            s => Msg::Failed(Why::Before, format!("helper stopped (exit {s:?})")),
        };
        let _ = tx.send(m);
    }
}

/// Update CG100+ over its own link. Messages arrive on the receiver; the last one is Done or Failed.
pub fn start_cable_update() -> mpsc::Receiver<UpMsg> {
    let (tx, rx) = mpsc::channel();
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || {
        let direct = unsafe { libc::geteuid() } == 0 || crate::usbfs::writable();
        let mut on_line = |line: &str| match UpMsg::parse(line) {
            Some(m) => {
                let end = matches!(m, UpMsg::Done(_) | UpMsg::Failed(_));
                let _ = tx.send(m);
                end
            }
            None => {
                log::line(&format!("helper: {line}"));
                false
            }
        };
        let m = match run_helper("update", direct, &mut on_line) {
            Ok((true, _)) => return,
            Ok((false, Some(126 | 127))) => UpMsg::Failed(UpFail::NoAuth),
            Ok((false, s)) => UpMsg::Failed(UpFail::Helper(format!("the helper stopped (exit {s:?})"))),
            Err(e) => UpMsg::Failed(UpFail::Helper(e)),
        };
        let _ = tx.send(m);
    });
    #[cfg(windows)]
    let _ = tx.send(UpMsg::Failed(UpFail::Helper("the cable link needs a driver Windows doesn't have".into())));
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let mut on_line = |line: &str| match UpMsg::parse(line) {
            Some(m) => {
                let end = matches!(m, UpMsg::Done(_) | UpMsg::Failed(_));
                let _ = tx.send(m);
                end
            }
            None => {
                log::line(&format!("helper: {line}"));
                false
            }
        };
        let m = match run_helper("update", true, &mut on_line) {
            Ok((true, _)) => return,
            Ok((false, s)) => UpMsg::Failed(UpFail::Helper(format!("the helper stopped (exit {s:?})"))),
            Err(e) => UpMsg::Failed(UpFail::Helper(e)),
        };
        let _ = tx.send(m);
    });
    rx
}

/// `--helper update`: sends the built-in CGOS.g3a to the running CG100+ and waits for it to save.
fn helper_update() -> i32 {
    use std::io::Write;
    let send = |m: UpMsg| {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{}", m.line());
        let _ = o.flush();
    };
    let data = match payload::get(link::NAME) {
        Ok(d) => d,
        Err(e) => {
            send(UpMsg::Failed(UpFail::Helper(format!("this download is damaged: {e}"))));
            return 1;
        }
    };
    #[cfg(target_os = "linux")]
    {
        let mut pipe = match crate::usbfs::UsbLink::open() {
            Ok(p) => p,
            Err(e) => {
                log::line(&format!("link: {e}"));
                send(UpMsg::Failed(UpFail::NoLink));
                return 1;
            }
        };
        let r = link::put(&mut pipe, link::NAME, &data, &mut |e| send(UpMsg::Ev(e)));
        send(match r {
            Ok(s) => UpMsg::Done(s),
            Err(f) => UpMsg::Failed(f),
        });
        0
    }
    #[cfg(windows)]
    {
        let _ = data;
        send(UpMsg::Failed(UpFail::Helper("the cable link needs a driver Windows doesn't have".into())));
        1
    }
    #[cfg(target_os = "macos")]
    {
        let mut pipe = match crate::mac_link::MacLink::open() {
            Ok(p) => p,
            Err(e) => {
                log::line(&format!("link: {e}"));
                send(UpMsg::Failed(UpFail::NoLink));
                return 1;
            }
        };
        let r = link::put(&mut pipe, link::NAME, &data, &mut |e| send(UpMsg::Ev(e)));
        send(match r {
            Ok(s) => UpMsg::Done(s),
            Err(f) => UpMsg::Failed(f),
        });
        0
    }
}

/// `--helper JOB|rescue|update` (JOB: Job::arg, "jailbreak", "restore,seen=big,saved"): runs as root under pkexec, prints one Msg per line.
pub fn helper_main(action: Option<&str>) -> i32 {
    use std::io::Write;
    if action == Some("update") {
        return helper_update();
    }
    #[cfg(target_os = "linux")]
    if let Some(a) = action.and_then(|a| a.strip_prefix("storage-")) {
        return crate::storage::root_storage(a);
    }
    let out = std::io::stdout();
    let mut send = |m: Msg| {
        let mut o = out.lock();
        let _ = writeln!(o, "{}", m.line());
        let _ = o.flush();
    };
    // No default: the helper writes flash, so it only ever does what the window asked for by name.
    if action == Some("rescue") {
        send(rescue());
        return 0;
    }
    let Some(job) = action.and_then(Job::from_arg) else {
        send(Msg::Failed(Why::Before, "helper: no action given".into()));
        return 2;
    };
    flash_retrying(job, &mut send);
    0
}

/// `info` / `dryrun [restore|storage]` from a terminal. Never writes flash. Dry runs act as if the files were
/// saved, so they get to the end and say whether the storage would be blanked.
pub fn cli(stage: Stage, mut job: Job) -> i32 {
    job.known.saved = true;
    let action = job.action;
    log::start(&format!("{stage:?} {}", job.arg()));
    let mut tr = match open() {
        Ok(t) => t,
        Err(f) => {
            println!("STOPPED: {f}");
            log::line(&format!("STOPPED: {f}"));
            return 1;
        }
    };
    let flasher = payload::get("flasher-bfd.bin").expect("flasher");
    let mut choose = |tr: &mut dyn proto::Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)| {
        let (k, w) = job::prepare(job, true, tr, ver, boot, ev)?;
        let files = if w.wipe { "files copied off, storage blanked, files put back" } else { "files stay" };
        match action {
            Action::Jailbreak if job.storage => {
                println!("would {} with {} ({files}) and copy {}; nothing written", action.tag(), k.storage_image().unwrap_or("?"), k.menu_bin())
            }
            Action::Jailbreak => println!("would {} with {} ({files}) and copy {}; nothing written", action.tag(), k.image(), k.menu_bin()),
            Action::Restore => println!("would {} with {} ({files}); nothing written", action.tag(), k.image_for(action).unwrap_or("?")),
            Action::Recover875 => println!("would ERASE EVERY FILE, then write {}; nothing written", k.image_for(action).unwrap_or("?")),
        }
        Ok(w)
    };
    let mut ev = |e: Event| {
        let l = Msg::Ev(e).line();
        log::line(&l);
        println!("{l}");
    };
    match proto::run(&mut tr, stage, &flasher, &mut choose, &mut ev) {
        Ok(_) => {
            println!("done");
            0
        }
        Err(f) => {
            println!("STOPPED: {f}");
            log::line(&format!("STOPPED: {f}"));
            1
        }
    }
}
