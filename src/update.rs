//! The app updates itself. On start the window fetches latest.json from the newest GitHub release of the
//! source repo (the release holds only that file; the builds are on Cloudflare Pages). When it names a newer
//! version, the first screen offers it, quietly; nothing happens unless the user says Update. Then: download
//! the archive for this platform, check its size and SHA-256, unpack it with the system's tar, make sure the
//! new build starts (`version`), swap it in for the running exe and start it. Every step goes to
//! casio-unlocked.log. Any failure, or no network, leaves the running build as it is.
//!
//! curl and tar are the system's (Windows 10 1803+ ships both in System32), as for the log upload: no TLS,
//! HTTP or zip code in the binary.

use crate::log;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const LATEST: &str = "https://github.com/PointOfPressure/casio-unlocked/releases/latest/download/latest.json";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// latest.json's key for this build.
pub const PLATFORM: &str = if cfg!(windows) { "windows-x86_64" } else { "linux-x86_64" };
/// The exe inside the archive.
const EXE: &str = if cfg!(windows) { "casio-unlocked.exe" } else { "casio-unlocked" };
/// Nothing we publish comes near this; a bigger number in latest.json is a mistake.
const MAX_SIZE: u64 = 100 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

pub enum Msg {
    /// A newer build is out.
    Found(Latest),
    /// Downloaded bytes of the total.
    Progress(u64, u64),
    /// The new build is in place at this path; start it and leave.
    Ready(PathBuf),
    /// Logged where it happened; the running build carries on.
    Failed,
}

// --- version compare --------------------------------------------------------------------------------

/// "0.4.0" -> [0, 4, 0]. A leading v is allowed; anything else that isn't digits and dots is not a version.
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let parts: Option<Vec<u64>> = v
        .split('.')
        .map(|p| (!p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok()).flatten())
        .collect();
    parts.filter(|p| !p.is_empty() && p.len() <= 4)
}

/// Is `remote` newer than `local`? Missing parts count as 0 (0.5 = 0.5.0). Unreadable: no.
pub fn newer(remote: &str, local: &str) -> bool {
    let (Some(mut r), Some(mut l)) = (parse_version(remote), parse_version(local)) else { return false };
    let n = r.len().max(l.len());
    r.resize(n, 0);
    l.resize(n, 0);
    r > l
}

// --- latest.json ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(n, _)| n == k).map(|(_, j)| j),
            _ => None,
        }
    }
    fn str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }
    fn num(&self) -> Option<f64> {
        if let Json::Num(n) = self { Some(*n) } else { None }
    }
}

/// A small, strict JSON reader (RFC 8259): enough for latest.json, no dependency.
pub fn parse_json(text: &str) -> Option<Json> {
    let mut p = Parser { s: text.as_bytes(), i: 0, depth: 0 };
    let v = p.value()?;
    p.ws();
    (p.i == p.s.len()).then_some(v)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    depth: u32,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn eat(&mut self, lit: &str) -> bool {
        let ok = self.s[self.i..].starts_with(lit.as_bytes());
        if ok {
            self.i += lit.len();
        }
        ok
    }
    fn value(&mut self) -> Option<Json> {
        self.ws();
        self.depth += 1;
        if self.depth > 32 {
            return None;
        }
        let v = match *self.s.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut v = vec![];
                self.ws();
                if !self.eat("}") {
                    loop {
                        self.ws();
                        let k = self.string()?;
                        self.ws();
                        self.eat(":").then_some(())?;
                        v.push((k, self.value()?));
                        self.ws();
                        if self.eat("}") {
                            break;
                        }
                        self.eat(",").then_some(())?;
                    }
                }
                Json::Obj(v)
            }
            b'[' => {
                self.i += 1;
                let mut v = vec![];
                self.ws();
                if !self.eat("]") {
                    loop {
                        v.push(self.value()?);
                        self.ws();
                        if self.eat("]") {
                            break;
                        }
                        self.eat(",").then_some(())?;
                    }
                }
                Json::Arr(v)
            }
            b'"' => Json::Str(self.string()?),
            b't' if self.eat("true") => Json::Bool(true),
            b'f' if self.eat("false") => Json::Bool(false),
            b'n' if self.eat("null") => Json::Null,
            b'-' | b'0'..=b'9' => {
                let st = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.i += 1;
                }
                Json::Num(std::str::from_utf8(&self.s[st..self.i]).ok()?.parse().ok()?)
            }
            _ => return None,
        };
        self.depth -= 1;
        Some(v)
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = std::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(h, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        self.eat("\"").then_some(())?;
        let mut o = String::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return Some(o),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => o.push('"'),
                        b'\\' => o.push('\\'),
                        b'/' => o.push('/'),
                        b'b' => o.push('\u{8}'),
                        b'f' => o.push('\u{c}'),
                        b'n' => o.push('\n'),
                        b'r' => o.push('\r'),
                        b't' => o.push('\t'),
                        b'u' => {
                            let mut u = self.hex4()?;
                            if (0xD800..0xDC00).contains(&u) {
                                self.eat("\\u").then_some(())?;
                                let lo = self.hex4()?;
                                (0xDC00..0xE000).contains(&lo).then_some(())?;
                                u = 0x10000 + ((u - 0xD800) << 10) + (lo - 0xDC00);
                            }
                            o.push(char::from_u32(u)?);
                        }
                        _ => return None,
                    }
                }
                c if c < 0x20 => return None,
                _ => {
                    // Copy the whole UTF-8 sequence this byte starts.
                    let st = self.i - 1;
                    while self.i < self.s.len() && self.s[self.i] & 0xC0 == 0x80 {
                        self.i += 1;
                    }
                    o.push_str(std::str::from_utf8(&self.s[st..self.i]).ok()?);
                }
            }
        }
    }
}

/// latest.json -> this platform's entry. Shape:
/// `{"version": "0.5.0", "platforms": {"linux-x86_64": {"url": "https://...", "sha256": "<64 hex>", "size": N}, ...}}`
pub fn parse_latest(text: &str, platform: &str) -> Option<Latest> {
    let j = parse_json(text)?;
    let version = j.get("version")?.str()?.trim().to_string();
    parse_version(&version)?;
    let p = j.get("platforms")?.get(platform)?;
    let url = p.get("url")?.str()?.to_string();
    let sha256 = p.get("sha256")?.str()?.to_ascii_lowercase();
    let size = p.get("size")?.num()?;
    let ok = url.starts_with("https://")
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && sha256.len() == 64
        && sha256.bytes().all(|b| b.is_ascii_hexdigit())
        && size >= 1.0
        && size <= MAX_SIZE as f64
        && size.fract() == 0.0;
    ok.then_some(Latest { version, url, sha256, size: size as u64 })
}

// --- the system's curl and tar ----------------------------------------------------------------------

fn tool(name: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // System32's own copies, whatever else is on PATH.
        let sys = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join(format!("{name}.exe")));
        let mut c = Command::new(sys.filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(name)));
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c.stdin(Stdio::null());
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new(name);
        c.stdin(Stdio::null());
        c
    }
}

/// Waits for `child` at most `limit`; kills it past that. Calls `tick` every 200 ms.
fn wait(mut child: std::process::Child, limit: Duration, mut tick: impl FnMut()) -> Result<std::process::ExitStatus, String> {
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Ok(s),
            Ok(None) if t.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("gave up after {} s", limit.as_secs()));
            }
            Ok(None) => {
                tick();
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Where latest.json is read from: CU_UPDATE_URL (for tests; file:// works) or the release.
fn latest_url() -> String {
    std::env::var("CU_UPDATE_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| LATEST.to_string())
}

/// On start, off the UI thread: a newer build, or None (up to date, no network, anything odd). Logged.
pub fn check() -> Option<Latest> {
    if std::env::var_os("CU_NO_UPDATE").is_some() {
        log::line("update: check off (CU_NO_UPDATE)");
        return None;
    }
    let url = latest_url();
    let out = tool("curl")
        .args(["-fsSL", "--max-time", "15", "--max-filesize", "65536", "--proto", "=https,file", "--proto-redir", "=https"])
        .arg(&url)
        .stderr(Stdio::null())
        .output();
    let text = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(o) => {
            log::line(&format!("update: no latest.json (curl exit {}), carrying on with {VERSION}", o.status.code().unwrap_or(-1)));
            return None;
        }
        Err(e) => {
            log::line(&format!("update: can't run curl ({e}), carrying on with {VERSION}"));
            return None;
        }
    };
    let Some(l) = parse_latest(&text, PLATFORM) else {
        log::line(&format!("update: latest.json unreadable or no {PLATFORM} entry, carrying on with {VERSION}"));
        return None;
    };
    if newer(&l.version, VERSION) {
        log::line(&format!("update: {} is out (running {VERSION}), offering it: {}", l.version, l.url));
        Some(l)
    } else {
        log::line(&format!("update: latest is {}, running {VERSION}: up to date", l.version));
        None
    }
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The exe in the unpacked folder (at the top or one folder down).
fn find_exe(dir: &Path, depth: u32) -> Option<PathBuf> {
    let mut subs = vec![];
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let ft = e.file_type().ok()?;
        if ft.is_file() && e.file_name() == EXE {
            return Some(p);
        }
        if ft.is_dir() {
            subs.push(p);
        }
    }
    if depth == 0 {
        return None;
    }
    subs.into_iter().find_map(|d| find_exe(&d, depth - 1))
}

/// Windows keeps the running exe here after the swap (a running exe can be renamed, not deleted).
pub fn old_path(exe: &Path) -> PathBuf {
    let stem = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "casio-unlocked".into());
    exe.with_file_name(format!("{stem}.old.exe"))
}

/// Linux writes the new build here first, then renames it over the exe in one step.
fn new_path(exe: &Path) -> PathBuf {
    let name = exe.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "casio-unlocked".into());
    exe.with_file_name(format!(".{name}.new"))
}

/// At start: removes what a previous update left (the old Windows exe, which stays locked until that process
/// has gone, so this tries for a while; a half-written Linux .new).
pub fn clean_up() {
    let Ok(exe) = std::env::current_exe() else { return };
    let left = if cfg!(windows) { old_path(&exe) } else { new_path(&exe) };
    if !left.exists() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..30 {
            if std::fs::remove_file(&left).is_ok() || !left.exists() {
                log::line(&format!("update: removed {}", left.display()));
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        log::line(&format!("update: couldn't remove {}", left.display()));
    });
}

/// Download, check, unpack, try, swap. Ok(exe) = the new build is at the running exe's path.
pub fn install(l: &Latest, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find this app's own file: {e}"))?;
    let dir = std::env::temp_dir().join(format!("casio-unlocked-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let r = install_in(l, &exe, &dir, progress);
    let _ = std::fs::remove_dir_all(&dir);
    r.map(|_| exe)
}

fn install_in(l: &Latest, exe: &Path, dir: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
    let name = l.url.rsplit('/').next().filter(|n| !n.is_empty() && !n.contains(['\\', ':'])).unwrap_or("download");
    let archive = dir.join(name);
    log::line(&format!("update: downloading {} ({} B) to {}", l.url, l.size, archive.display()));
    let child = tool("curl")
        .args(["-fsSL", "--max-time", "600", "--proto", "=https", "--proto-redir", "=https", "--max-filesize"])
        .arg((l.size + 1).to_string())
        .arg("-o")
        .arg(&archive)
        .arg(&l.url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("can't run curl: {e}"))?;
    let st = wait(child, Duration::from_secs(620), || {
        progress(std::fs::metadata(&archive).map_or(0, |m| m.len()).min(l.size), l.size)
    })?;
    if !st.success() {
        return Err(format!("download failed (curl exit {})", st.code().unwrap_or(-1)));
    }
    let got = std::fs::metadata(&archive).map_err(|e| e.to_string())?.len();
    progress(got.min(l.size), l.size);
    if got != l.size {
        return Err(format!("download is {got} B, latest.json says {} B", l.size));
    }
    let sum = sha256_file(&archive).map_err(|e| e.to_string())?;
    if sum != l.sha256 {
        return Err(format!("SHA-256 mismatch: got {sum}, latest.json says {}", l.sha256));
    }
    log::line(&format!("update: downloaded {got} B, SHA-256 {sum} matches"));

    let out = dir.join("unpacked");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let child = tool("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&out)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("can't run tar: {e}"))?;
    let st = wait(child, Duration::from_secs(120), || {})?;
    if !st.success() {
        return Err(format!("unpacking failed (tar exit {})", st.code().unwrap_or(-1)));
    }
    let new = find_exe(&out, 2).ok_or_else(|| format!("no {EXE} in the download"))?;
    log::line(&format!("update: unpacked {}", new.display()));

    // The new build must start and say it is the version latest.json named, before it replaces this one.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
    }
    let mut child = Command::new(&new)
        .arg("version")
        .env("CU_NO_UPDATE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("the new build doesn't start: {e}"))?;
    let so = child.stdout.take();
    // One short line: it fits the pipe, so reading after the wait can't block the child.
    let st = wait(child, Duration::from_secs(30), || {})?;
    let mut said = String::new();
    if let Some(mut so) = so {
        let _ = so.read_to_string(&mut said);
    }
    if !st.success() {
        return Err(format!("the new build didn't run (exit {})", st.code().unwrap_or(-1)));
    }
    let said = said.trim();
    if said != format!("casio-unlocked {}", l.version) {
        return Err(format!("the new build says {said:?}, expected casio-unlocked {}", l.version));
    }
    log::line(&format!("update: the new build starts and says {said}"));
    swap(exe, &new)?;
    Ok(())
}

/// Puts `new` where the running exe is.
#[cfg(windows)]
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("can't move the running app aside: {e}"))?;
    if let Err(e) = std::fs::copy(new, exe) {
        let _ = std::fs::remove_file(exe);
        let back = std::fs::rename(&old, exe);
        return Err(format!("can't write the new app ({e}); put the old one back: {}", if back.is_ok() { "yes" } else { "NO" }));
    }
    log::line(&format!("update: running exe moved to {}, new one written to {}", old.display(), exe.display()));
    Ok(())
}

/// Puts `new` where the running exe is: written beside it, then renamed over it in one step (the running
/// process keeps its own copy until it ends).
#[cfg(not(windows))]
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = new_path(exe);
    let _ = std::fs::remove_file(&tmp);
    std::fs::copy(new, &tmp).map_err(|e| format!("can't write beside {}: {e}", exe.display()))?;
    let mode = std::fs::metadata(exe).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755) | 0o500;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("can't replace {}: {e}", exe.display()));
    }
    log::line(&format!("update: replaced {}", exe.display()));
    Ok(())
}

/// Starts the new build (it opens its own window) and ends this one.
pub fn relaunch(exe: &Path) -> ! {
    log::line(&format!("update: starting {}", exe.display()));
    let r = Command::new(exe).env("CU_UPDATED_FROM", VERSION).env_remove("CU_UPDATE_URL").stdin(Stdio::null()).spawn();
    match r {
        Ok(c) => log::line(&format!("update: started pid {}, this one ({VERSION}) closes", c.id())),
        Err(e) => log::line(&format!("update: couldn't start the new build ({e}); it's in place for next time")),
    }
    std::process::exit(0)
}

/// The window starts this: one check, then an install only when asked (`go`).
pub fn start_check(tx: std::sync::mpsc::Sender<Msg>) {
    clean_up();
    std::thread::spawn(move || {
        if let Some(l) = check() {
            let _ = tx.send(Msg::Found(l));
        }
    });
}

pub fn start_install(l: Latest) -> std::sync::mpsc::Receiver<Msg> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let tx2 = tx.clone();
        let r = install(&l, &mut |n, t| {
            let _ = tx2.send(Msg::Progress(n, t));
        });
        let _ = tx.send(match r {
            Ok(exe) => {
                log::send(&format!("updated to {}", l.version), true);
                Msg::Ready(exe)
            }
            Err(e) => {
                log::line(&format!("update failed: {e}; carrying on with {VERSION}"));
                Msg::Failed
            }
        });
    });
    rx
}
