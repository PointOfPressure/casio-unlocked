//! Update CG100+ over its own USB link while it runs: the add-in link of ~/dev/cg100-addins lib/remote.c
//! (gint's fxlink bulk interface, 07cf:6102 with a vendor interface ff/77), driven the way
//! ~/dev/cg100/bin/cg100-remote put=CGOS.g3a does it:
//!   putstat               -> text "putstat none" or "put NAME SIZE RC" (the last upload): proves it answers
//!   putb NAME PACKED SIZE -> "ok 0", or "error N" (5: over 900 KiB packed, 2: no memory)
//!   putc <=1024 bytes     -> "ok BYTES-SO-FAR", once per part
//!   pute                  -> no answer: CG100+ closes the link, deletes the old CGOS.g3a, writes the new one in
//!                            32 KiB parts, notes the result in PUTLAST.TXT and exits with 3; the menu starts it
//!                            again from storage and it opens a fresh link
//!   putstat               -> "put CGOS.g3a SIZE 0" when it saved
//! The saving step has no link, so nothing can be seen of it from here: only whether the link comes back.
//! It took 69-75 s for 776-816 KB builds and about 6 minutes for the 1 Dec 20:40 one (821,818 B packed).

use crate::lz;
use std::collections::VecDeque;
use std::time::Duration;

/// CG100+ refuses packed uploads over this (remote.c put_begin, error 5): bigger blocks from malloc run
/// into memory the OS still uses (a 1.1 MB upload froze the calculator).
pub const CAP: usize = 900 << 10;
/// How long the window waits for CG100+ to come back after the last part. Seen: 70 s to 6 minutes.
pub const SAVE_TIMEOUT: Duration = Duration::from_secs(600);
/// How long the old link may take to go away after "pute".
const GONE_WAIT: Duration = Duration::from_secs(60);
const PART: usize = 1024;
pub const NAME: &str = "CGOS.g3a";

/// One USB link to an add-in, or a stand-in for one (selftest).
pub trait Pipe {
    /// One bulk OUT transfer.
    fn send(&mut self, data: &[u8]) -> Result<(), String>;
    /// At most one bulk IN transfer; empty when nothing came within `ms`.
    fn recv(&mut self, ms: u32) -> Result<Vec<u8>, String>;
    /// Lets go of the link (the add-in is about to close it).
    fn close(&mut self);
    /// The link that was open is still on USB (same device address).
    fn still_there(&mut self) -> bool;
    /// Opens a link if an add-in has one on USB now. Ok(false): none yet.
    fn reopen(&mut self) -> Result<bool, String>;
    fn sleep(&mut self, d: Duration);
    /// Time since the pipe was made.
    fn elapsed(&self) -> Duration;
}

/// fxlink message: version 0x100, size, transfer size (all LE), application[16], type[16], data.
pub fn message(app: &str, ty: &str, data: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(44 + data.len());
    m.extend(0x100u32.to_le_bytes());
    m.extend((data.len() as u32).to_le_bytes());
    m.extend(0u32.to_le_bytes());
    for s in [app, ty] {
        let mut f = [0u8; 16];
        f[..s.len().min(16)].copy_from_slice(&s.as_bytes()[..s.len().min(16)]);
        m.extend(f);
    }
    m.extend_from_slice(data);
    m
}

/// (application, type, data) of one whole message at the start of `buf`, and its length.
pub fn parse(buf: &[u8]) -> Result<Option<(String, String, Vec<u8>, usize)>, String> {
    if buf.len() < 44 {
        return Ok(None);
    }
    if u32::from_le_bytes(buf[0..4].try_into().unwrap()) != 0x100 {
        return Err("unexpected data on the link".into());
    }
    let size = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
    if buf.len() < 44 + size {
        return Ok(None);
    }
    let s = |r: std::ops::Range<usize>| String::from_utf8_lossy(&buf[r]).trim_end_matches('\0').to_string();
    Ok(Some((s(12..28), s(28..44), buf[44..44 + size].to_vec(), 44 + size)))
}

struct Talk<'a> {
    p: &'a mut dyn Pipe,
    buf: Vec<u8>,
}

impl Talk<'_> {
    fn send(&mut self, ty: &str, data: &[u8]) -> Result<(), String> {
        self.p.send(&message("cg", ty, data))
    }
    /// The next text message, or None if nothing came within `within`.
    fn text(&mut self, within: Duration) -> Result<Option<String>, String> {
        let end = self.p.elapsed() + within;
        loop {
            while let Some((app, ty, data, n)) = parse(&self.buf)? {
                self.buf.drain(..n);
                if app == "fxlink" && ty == "text" {
                    return Ok(Some(String::from_utf8_lossy(&data).trim_end_matches('\0').to_string()));
                }
            }
            if self.p.elapsed() >= end {
                return Ok(None);
            }
            let got = self.p.recv(500)?;
            self.buf.extend(got);
        }
    }
    fn ask(&mut self, ty: &str, data: &[u8], within: Duration) -> Result<Option<String>, String> {
        self.send(ty, data)?;
        self.text(within)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpEv {
    /// (bytes, packed bytes)
    Packed(usize, usize),
    /// CG100+ answered; what it said about the last upload.
    Asked(String),
    /// (packed bytes sent, of)
    Sent(usize, usize),
    /// Last part sent: CG100+ is saving with its link closed.
    Saving,
    /// Seconds since saving began, while waiting for the link to come back.
    Waiting(u64),
    Back(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpFail {
    /// No add-in link on USB.
    NoLink,
    /// A link, but nothing answered.
    NoAnswer,
    /// Packed size over CAP: never sent.
    TooBig(usize),
    /// CG100+ said no before taking any data.
    Refused(String),
    /// Stopped while sending: nothing saved, the old CG100+ is still there.
    Broke(String),
    /// Seconds waited after the last part without the link coming back.
    Timeout(u64),
    /// It came back but says it didn't save.
    NotSaved(String),
    /// Linux: the password prompt was cancelled.
    NoAuth,
    /// The helper couldn't start or stopped without a result.
    Helper(String),
}

impl UpFail {
    /// True when the calculator's storage is as it was.
    pub fn nothing_changed(&self) -> bool {
        !matches!(self, UpFail::Timeout(_) | UpFail::NotSaved(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpMsg {
    Ev(UpEv),
    /// CG100+'s answer after the restart.
    Done(String),
    Failed(UpFail),
}

fn clean(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

impl UpMsg {
    /// One line per message, for the Linux root helper's stdout.
    pub fn line(&self) -> String {
        let l = match self {
            UpMsg::Ev(UpEv::Packed(a, b)) => format!("packed {a} {b}"),
            UpMsg::Ev(UpEv::Asked(s)) => format!("asked {}", clean(s)),
            UpMsg::Ev(UpEv::Sent(a, b)) => format!("sent {a} {b}"),
            UpMsg::Ev(UpEv::Saving) => "saving".into(),
            UpMsg::Ev(UpEv::Waiting(s)) => format!("waiting {s}"),
            UpMsg::Ev(UpEv::Back(s)) => format!("back {s}"),
            UpMsg::Done(s) => format!("done {}", clean(s)),
            UpMsg::Failed(f) => match f {
                UpFail::NoLink => "failed nolink".into(),
                UpFail::NoAnswer => "failed noanswer".into(),
                UpFail::TooBig(n) => format!("failed toobig {n}"),
                UpFail::Refused(s) => format!("failed refused {}", clean(s)),
                UpFail::Broke(s) => format!("failed broke {}", clean(s)),
                UpFail::Timeout(s) => format!("failed timeout {s}"),
                UpFail::NotSaved(s) => format!("failed notsaved {}", clean(s)),
                UpFail::NoAuth => "failed noauth".into(),
                UpFail::Helper(s) => format!("failed helper {}", clean(s)),
            },
        };
        format!("upd {l}")
    }

    pub fn parse(l: &str) -> Option<UpMsg> {
        let l = l.strip_prefix("upd ")?;
        let (k, rest) = l.split_once(' ').unwrap_or((l, ""));
        let mut nums = rest.split(' ').map(|s| s.parse::<usize>().ok());
        let mut num = || nums.next().flatten();
        Some(match k {
            "packed" => UpMsg::Ev(UpEv::Packed(num()?, num()?)),
            "asked" => UpMsg::Ev(UpEv::Asked(rest.into())),
            "sent" => UpMsg::Ev(UpEv::Sent(num()?, num()?)),
            "saving" => UpMsg::Ev(UpEv::Saving),
            "waiting" => UpMsg::Ev(UpEv::Waiting(num()? as u64)),
            "back" => UpMsg::Ev(UpEv::Back(num()? as u64)),
            "done" => UpMsg::Done(rest.into()),
            "failed" => {
                let (f, r) = rest.split_once(' ').unwrap_or((rest, ""));
                UpMsg::Failed(match f {
                    "nolink" => UpFail::NoLink,
                    "noanswer" => UpFail::NoAnswer,
                    "toobig" => UpFail::TooBig(r.parse().ok()?),
                    "refused" => UpFail::Refused(r.into()),
                    "broke" => UpFail::Broke(r.into()),
                    "timeout" => UpFail::Timeout(r.parse().ok()?),
                    "notsaved" => UpFail::NotSaved(r.into()),
                    "noauth" => UpFail::NoAuth,
                    _ => UpFail::Helper(r.into()),
                })
            }
            _ => return None,
        })
    }
}

/// The answer CG100+ gives after saving `size` bytes as `name`: "put NAME SIZE 0".
pub fn saved_ok(reply: &str, name: &str, size: usize) -> bool {
    let p: Vec<&str> = reply.split_whitespace().collect();
    p.len() == 4 && p[0] == "put" && p[1] == name && p[2].parse() == Ok(size) && p[3] == "0"
}

/// putstat, a few times: CG100+ drops its link once while it starts, so a fresh one may be needed.
fn putstat(t: &mut Talk, tries: u32) -> Result<Option<String>, String> {
    for i in 0..tries {
        match t.ask("putstat", &[], Duration::from_secs(5)) {
            Ok(Some(s)) => return Ok(Some(s)),
            Ok(None) | Err(_) if i + 1 < tries => {
                t.buf.clear();
                t.p.sleep(Duration::from_secs(2));
                let _ = t.p.reopen();
            }
            Ok(None) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Sends `raw` as `name` to the running add-in and waits for it to save and come back.
/// Ok: CG100+'s own answer ("put CGOS.g3a SIZE 0").
pub fn put(p: &mut dyn Pipe, name: &str, raw: &[u8], ev: &mut dyn FnMut(UpEv)) -> Result<String, UpFail> {
    let packed = lz::pack(raw);
    ev(UpEv::Packed(raw.len(), packed.len()));
    if packed.len() > CAP {
        return Err(UpFail::TooBig(packed.len()));
    }
    let mut t = Talk { p, buf: vec![] };
    let before = match putstat(&mut t, 2) {
        Ok(Some(s)) => s,
        _ => return Err(UpFail::NoAnswer),
    };
    ev(UpEv::Asked(before));

    let mut head = [0u8; 20];
    head[..name.len().min(12)].copy_from_slice(&name.as_bytes()[..name.len().min(12)]);
    head[12..16].copy_from_slice(&(packed.len() as u32).to_be_bytes());
    head[16..20].copy_from_slice(&(raw.len() as u32).to_be_bytes());
    match t.ask("putb", &head, Duration::from_secs(5)) {
        Ok(Some(r)) if r == "ok 0" => {}
        Ok(Some(r)) => return Err(UpFail::Refused(r)),
        Ok(None) => return Err(UpFail::Broke("no answer to the start of the upload".into())),
        Err(e) => return Err(UpFail::Broke(e)),
    }
    for (k, part) in packed.chunks(PART).enumerate() {
        let upto = (k * PART + part.len()).to_string();
        match t.ask("putc", part, Duration::from_secs(5)) {
            Ok(Some(r)) if r.strip_prefix("ok ") == Some(upto.as_str()) => {}
            Ok(r) => return Err(UpFail::Broke(format!("at byte {}: {}", k * PART, r.unwrap_or("no answer".into())))),
            Err(e) => return Err(UpFail::Broke(format!("at byte {}: {e}", k * PART))),
        }
        ev(UpEv::Sent(k * PART + part.len(), packed.len()));
    }

    // Saving: the link goes, then (after the save and a restart) comes back.
    ev(UpEv::Saving);
    let t0 = t.p.elapsed();
    let since = |p: &dyn Pipe| (p.elapsed() - t0).as_secs();
    let _ = t.send("pute", &[]);
    t.p.close();
    while t.p.still_there() {
        if t.p.elapsed() - t0 > GONE_WAIT {
            return Err(UpFail::Broke("CG100+ kept its link open after the last part, so it never started saving".into()));
        }
        t.p.sleep(Duration::from_millis(500));
    }
    let mut told = 0;
    loop {
        if t.p.reopen().unwrap_or(false) {
            break;
        }
        let s = since(t.p);
        if t.p.elapsed() - t0 > SAVE_TIMEOUT {
            return Err(UpFail::Timeout(s));
        }
        if s >= told + 5 {
            told = s;
            ev(UpEv::Waiting(s));
        }
        t.p.sleep(Duration::from_secs(1));
    }
    ev(UpEv::Back(since(t.p)));
    t.buf.clear();
    match putstat(&mut t, 6) {
        Ok(Some(r)) if saved_ok(&r, name, raw.len()) => Ok(r),
        Ok(Some(r)) => Err(UpFail::NotSaved(r)),
        _ => Err(UpFail::NotSaved("no answer after it started again".into())),
    }
}

/// The packed size of the built-in CG100+, worked out once.
pub fn packed_cgos() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| crate::payload::get(NAME).map(|d| lz::pack(&d).len()).unwrap_or(usize::MAX))
}

/// Whether this build can use the cable at all: Linux talks to the link through usbfs. Windows has no
/// driver for gint's vendor interface (it announces no WinUSB descriptors), so it uses USB Flash only.
pub const CABLE: bool = cfg!(target_os = "linux");

// ------------------------------------------------------------------ the add-in, simulated

/// What the simulated CG100+ does (selftest).
#[derive(Clone)]
pub struct Behave {
    pub answers: bool,
    /// Reply to putb instead of "ok 0".
    pub refuse: Option<&'static str>,
    /// Stop acknowledging parts after this many bytes.
    pub break_at: Option<usize>,
    /// Seconds from "pute" until its link is back; None: never.
    pub back_after: Option<u64>,
    /// Result the save reports when it isn't 0 by itself.
    pub save_rc: i32,
}

impl Default for Behave {
    fn default() -> Self {
        Behave { answers: true, refuse: None, break_at: None, back_after: Some(75), save_rc: 0 }
    }
}

/// lib/remote.c's put messages on a virtual clock, so the selftest waits no real minutes.
pub struct MockAddin {
    pub b: Behave,
    clock: Duration,
    out: VecDeque<Vec<u8>>,
    up: bool,
    addr: u32,
    host_addr: u32,
    name: String,
    buf: Vec<u8>,
    size: usize,
    total: usize,
    back_at: Option<Duration>,
    pub putlast: String,
    /// Message types received, in order.
    pub got: Vec<String>,
    /// What CG100+ would have saved, byte for byte.
    pub saved: Option<Vec<u8>>,
}

impl MockAddin {
    pub fn new(b: Behave) -> Self {
        MockAddin {
            b,
            clock: Duration::ZERO,
            out: VecDeque::new(),
            up: true,
            addr: 7,
            host_addr: 7,
            name: String::new(),
            buf: vec![],
            size: 0,
            total: 0,
            back_at: None,
            putlast: "putstat none".into(),
            got: vec![],
            saved: None,
        }
    }
    fn text(&mut self, s: &str) {
        self.out.push_back(message("fxlink", "text", s.as_bytes()));
    }
}

impl Pipe for MockAddin {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        if !self.up || self.addr != self.host_addr {
            return Err("no device".into());
        }
        let Some((app, ty, d, _)) = parse(data)? else { return Err("short message".into()) };
        self.got.push(ty.clone());
        if !self.b.answers || app != "cg" {
            return Ok(());
        }
        match ty.as_str() {
            "putstat" => {
                let s = self.putlast.clone();
                self.text(&s);
            }
            "putb" => {
                self.name = String::from_utf8_lossy(&d[..12]).trim_end_matches('\0').to_string();
                self.size = u32::from_be_bytes(d[12..16].try_into().unwrap()) as usize;
                self.total = u32::from_be_bytes(d[16..20].try_into().unwrap()) as usize;
                self.buf.clear();
                if self.size > CAP {
                    self.text("error 5");
                } else if let Some(r) = self.b.refuse {
                    self.text(r);
                } else {
                    self.text("ok 0");
                }
            }
            "putc" => {
                if self.b.break_at.is_some_and(|k| self.buf.len() >= k) || self.buf.len() + d.len() > self.size {
                    self.text("error 4");
                } else {
                    self.buf.extend(d);
                    let s = format!("ok {}", self.buf.len());
                    self.text(&s);
                }
            }
            "pute" => {
                // usb_close(), save, PUTLAST.TXT, exit(3); the menu starts it again.
                self.up = false;
                let r = if self.buf.len() == self.size { lz::unpack(&self.buf, self.total) } else { Err(-200) };
                let rc = match (&r, self.b.save_rc) {
                    (Ok(_), 0) => 0,
                    (Ok(_), rc) => rc,
                    (Err(rc), _) => *rc,
                };
                if rc == 0 {
                    self.saved = r.ok();
                }
                self.putlast = format!("put {} {} {rc}", self.name, if rc == 0 { self.total } else { self.buf.len() });
                self.back_at = self.b.back_after.map(|s| self.clock + Duration::from_secs(s));
            }
            _ => {}
        }
        Ok(())
    }
    fn recv(&mut self, ms: u32) -> Result<Vec<u8>, String> {
        if !self.up || self.addr != self.host_addr {
            return Err("no device".into());
        }
        match self.out.pop_front() {
            Some(m) => Ok(m),
            None => {
                self.clock += Duration::from_millis(ms as u64);
                Ok(vec![])
            }
        }
    }
    fn close(&mut self) {}
    fn still_there(&mut self) -> bool {
        self.up && self.addr == self.host_addr
    }
    fn reopen(&mut self) -> Result<bool, String> {
        if !self.up && self.back_at.is_some_and(|t| self.clock >= t) {
            self.up = true;
            self.addr += 1;
            self.back_at = None;
        }
        if self.up {
            self.host_addr = self.addr;
        }
        Ok(self.up)
    }
    fn sleep(&mut self, d: Duration) {
        self.clock += d;
    }
    fn elapsed(&self) -> Duration {
        self.clock
    }
}
