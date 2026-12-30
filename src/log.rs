//! casio-unlocked.log, next to the app: every run appends what happened (USB modes, each step of the
//! write, the exact error), so one file sent by a user is enough to see why a flash or copy failed.
//! The Linux root helper can't write the user's file; it prints `note ...` lines the window logs instead.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const NAME: &str = "casio-unlocked.log";
/// Past this the file starts again, so it never grows without bound.
const MAX: u64 = 2 << 20;

static HELPER: AtomicBool = AtomicBool::new(false);
/// Where in the file this run's lines not yet sent start.
static SENT: Mutex<u64> = Mutex::new(0);
/// Where the release build sends logs: the relay on the downloads site (functions/api/log.js), which passes
/// them to Discord. Set at build time by tools/make-dist.sh; a build without it sends nothing.
const HOOK: Option<&str> = option_env!("CU_LOG_HOOK");
static FILE: Mutex<Option<(PathBuf, std::fs::File)>> = Mutex::new(None);

/// Beside the exe, where users look. Inside a Mac's .app nobody looks, and a file there breaks its signature: then the
/// person's Library/Logs.
pub fn place(exe: &std::path::Path, home: Option<PathBuf>) -> Option<PathBuf> {
    let d = exe.parent()?;
    if d.ends_with("Contents/MacOS") { home.map(|h| h.join("Library/Logs").join(NAME)) } else { Some(d.join(NAME)) }
}

/// `place` if that folder is writable (where users look), else the temp folder.
fn open() -> Option<(PathBuf, std::fs::File)> {
    let place = std::env::current_exe().ok().and_then(|e| place(&e, std::env::var_os("HOME").map(PathBuf::from)));
    for p in place.into_iter().chain([std::env::temp_dir().join(NAME)]) {
        let big = std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX);
        let f = std::fs::OpenOptions::new().create(true).append(!big).write(true).truncate(big).open(&p);
        if let Ok(f) = f {
            return Some((p, f));
        }
    }
    None
}

/// UTC "YYYY-MM-DD HH:MM:SS.mmm".
pub fn stamp() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let (s, ms) = (d.as_secs() as i64, d.subsec_millis());
    let (days, t) = (s.div_euclid(86400), s.rem_euclid(86400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{ms:03}", t / 3600, t / 60 % 60, t % 60)
}

/// The window (and the CLI modes): open the file and write a header for this run.
pub fn start(mode: &str) {
    let f = open();
    *SENT.lock().unwrap() = f.as_ref().and_then(|(_, f)| f.metadata().ok()).map_or(0, |m| m.len());
    *FILE.lock().unwrap() = f;
    line(&format!(
        "==== casio-unlocked {}{} {mode}, {} {} ====",
        env!("CARGO_PKG_VERSION"),
        option_env!("CU_TAG").map(|t| format!(" ({t})")).unwrap_or_default(),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    std::panic::set_hook(Box::new(|p| {
        line(&format!("PANIC: {p}"));
        eprintln!("{p}");
        // The write first: sending the log may take 15 s, and an abort may follow this hook.
        crate::hold::wait_for_write();
        send("panic", true);
    }));
}

/// The Linux root helper: log lines go to stdout for the window to write.
pub fn helper() {
    HELPER.store(true, Ordering::Relaxed);
}

pub fn line(s: &str) {
    let s = s.replace(['\n', '\r'], " ");
    if HELPER.load(Ordering::Relaxed) {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "note {s}");
        let _ = o.flush();
        return;
    }
    if let Some((_, f)) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(f, "{} {s}", stamp());
        let _ = f.flush();
    }
}

pub fn path() -> Option<PathBuf> {
    FILE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(p, _)| p.clone())
}

/// Opens the file manager on the log, file selected where the platform allows.
pub fn show() {
    let Some(p) = path() else { return };
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
    #[cfg(target_os = "linux")]
    {
        let sel = std::process::Command::new("dbus-send")
            .args([
                "--session",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:file://{}", p.display()))
            .arg("string:")
            .status()
            .is_ok_and(|s| s.success());
        if !sel && let Some(d) = p.parent() {
            let _ = std::process::Command::new("xdg-open").arg(d).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(p).spawn();
}

/// Opens a folder in the file manager.
pub fn open_folder(p: &std::path::Path) {
    let app = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    let _ = std::process::Command::new(app).arg(p).spawn();
}

/// Paths carry the user's name (C:\\Users\\NAME, /home/NAME): swap the home folder for ~ and the name for <user>.
fn scrub(text: &str) -> String {
    let mut t = text.to_string();
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    if home.len() > 3 {
        t = t.replace(&home, "~");
        t = t.replace(&home.to_lowercase(), "~");
    }
    for k in ["USERNAME", "USER", "SUDO_USER"] {
        if let Ok(u) = std::env::var(k)
            && u.len() >= 3
            && !u.chars().all(|c| c.is_ascii_digit())
        {
            t = t.replace(&u, "<user>");
        }
    }
    t
}

/// Where logs go. Test builds (--features fake-drive) can point it at a relay on this computer: CU_FAKE_HOOK.
fn hook() -> Option<String> {
    #[cfg(feature = "fake-drive")]
    if let Ok(h) = std::env::var("CU_FAKE_HOOK") {
        return h.starts_with("http://127.0.0.1:").then_some(h);
    }
    HOOK.filter(|h| h.starts_with("https://")).map(String::from)
}

/// This run's lines not sent yet, scrubbed, and where they start and end in the file. They count as sent from
/// here on; `unsent` takes that back.
fn fresh() -> Option<(String, u64, u64)> {
    let p = path()?;
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    let all = std::fs::read(&p).ok()?;
    // The file restarted past MAX: send from its start.
    let from = if (*sent as usize) <= all.len() { *sent as usize } else { 0 };
    *sent = all.len() as u64;
    Some((scrub(&String::from_utf8_lossy(&all[from..])), from as u64, all.len() as u64))
}

/// A send that failed: its lines go with the next one, unless another send has carried on past them.
fn unsent(from: u64, to: u64) {
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    if *sent == to {
        *sent = from;
    }
}

/// Sends this run's new log lines to the team (the log relay, through curl: Windows 10+ and most Linux
/// desktops have it, and it keeps TLS out of the binary). `why` heads the message ("jailbreak failed").
/// Off the UI thread unless `wait`, used when the app is closing so the send isn't cut off.
pub fn send(why: &str, wait: bool) {
    let Some(hook) = hook() else { return };
    if HELPER.load(Ordering::Relaxed) {
        return;
    }
    let Some((text, from, to)) = fresh() else { return };
    if from == to {
        return;
    }
    let why = scrub(why);
    let job = move || {
        let ok = post(&hook, &why, &text);
        if !ok {
            unsent(from, to);
        }
        line(if ok { "log sent" } else { "log not sent (no curl or no internet)" });
    };
    if wait {
        job();
    } else {
        std::thread::spawn(job);
    }
}

/// Sends the calculator's error log (src/calclog.rs) after this run's new lines, as one file, and waits for the
/// answer: true only when the relay said it was passed on, so the calculator's copy can be emptied.
pub fn send_calc(why: &str, calc: &str) -> bool {
    let Some(hook) = hook() else { return false };
    let (mine, from, to) = fresh().unwrap_or_default();
    let ok = post(&hook, why, &format!("{mine}\n==== CG100P.LOG from the calculator ====\n{calc}"));
    if !ok {
        unsent(from, to);
    }
    ok
}

/// One message with one text file, in the shape functions/api/log.js takes. True when it arrived: the relay
/// answers "ok" once Discord has it (a hook straight to Discord answers with nothing).
fn post(hook: &str, why: &str, text: &str) -> bool {
    let f = std::env::temp_dir().join(format!("casio-unlocked-send-{}-{}.log", std::process::id(), stamp_ms()));
    if std::fs::write(&f, text).is_err() {
        return false;
    }
    let head = format!(
        "{} {} {}: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        why.chars().take(300).collect::<String>()
    );
    let json = format!("{{\"content\":{},\"allowed_mentions\":{{\"parse\":[]}}}}", json_str(&head));
    let mut c = std::process::Command::new("curl");
    c.args(["-sf", "--max-time", "15", "--form-string"])
        .arg(format!("payload_json={json}"))
        .arg("-F")
        .arg(format!("files[0]=@{};filename=casio-unlocked.log;type=text/plain", f.display()))
        .arg(hook)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
    }
    let ok = c.output().is_ok_and(|o| o.status.success() && matches!(o.stdout.trim_ascii(), b"ok" | b""));
    let _ = std::fs::remove_file(&f);
    ok
}

fn stamp_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}
