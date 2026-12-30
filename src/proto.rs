//! CASIO Protocol 7 OS update, ported from ref/restore/cg100_restore.py.
//! Same packets, same order, same checks. `selftest` proves the packets are byte-identical.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

pub const OS_START: usize = 0x20000;
pub const OS_END: usize = 0xB60000;
pub const FLASH_ADDR: u32 = 0xA002_0000;
pub const LOAD_ADDR: u32 = 0x8C0D_2800;
pub const FLASHER_SIZE: usize = 0x1077F;
pub const CHUNK: usize = 0x1000;
pub const BOOT_READ: usize = 0x10000;
pub const ID_IN_BOOT: usize = 0x300;
pub const ID_IN_IMAGE: usize = 0xB5FE80;
pub const VER_IN_IMAGE: usize = 0x20020;
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The calc's storage (its file system and the flash layer under it), to the end of the 32 MB chip.
pub const USER_ADDR: u32 = 0xA0C8_0000;
pub const USER_LEN: usize = 0x138_0000;
/// The calc drops off USB while it erases what's about to be written, then comes back.
pub const BACK_WITHIN: Duration = Duration::from_secs(120);
const BACK_WITHIN_WIPE: Duration = Duration::from_secs(300);
/// The calc sums the whole range before it answers a verify: more time for the 20 MB storage area.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The calc answered something the official app would not accept.
    Proto(String),
    /// The device went away or the transport failed.
    Gone(String),
    /// The bootcode's OS ERROR screen: it answers the opening check with NAK 04.
    OsErrorMode,
    /// Stopped before writing anything, by choice (model/version).
    Refused(String),
    /// The calc rejected the 16-bit sum three times.
    Rejected,
    /// Stopped before writing anything: this write changes the storage layout, so the files have to be
    /// copied off in USB Flash mode first (src/layout.rs).
    NeedFiles(String),
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Fail::Proto(s) | Fail::Gone(s) | Fail::Refused(s) | Fail::NeedFiles(s) => f.write_str(s),
            Fail::OsErrorMode => f.write_str("calc is in OS ERROR mode (check answered with NAK 04)"),
            Fail::Rejected => f.write_str("calc rejected the write 3 times"),
        }
    }
}

pub type R<T> = Result<T, Fail>;

fn proto<T>(s: String) -> R<T> {
    Err(Fail::Proto(s))
}

// ------------------------------------------------------------ packets

pub fn checksum(body: &[u8]) -> [u8; 2] {
    let s: u32 = body.iter().map(|&b| b as u32).sum();
    let v = (s.wrapping_neg()) & 0xFF;
    hex2(v as u8)
}

fn hex2(v: u8) -> [u8; 2] {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    [H[(v >> 4) as usize], H[(v & 15) as usize]]
}

fn hexn(v: u32, digits: usize) -> Vec<u8> {
    format!("{:0width$X}", v, width = digits).into_bytes()
}

pub fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 8);
    for &b in data {
        if b == b'\\' {
            out.extend_from_slice(b"\\\\");
        } else if b < 0x20 {
            out.push(b'\\');
            out.push(b + 0x20);
        } else {
            out.push(b);
        }
    }
    out
}

pub fn unescape(data: &[u8]) -> R<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let mut b = data[i];
        i += 1;
        if b == 0x5C {
            b = *data.get(i).ok_or_else(|| Fail::Proto("escape at end of data".into()))?;
            i += 1;
            if b != 0x5C {
                b = b.wrapping_sub(0x20);
            }
        }
        out.push(b);
    }
    Ok(out)
}

pub fn packet(ptype: u8, st: u8, data: Option<&[u8]>, nul: bool) -> Vec<u8> {
    let mut body = hex2(st).to_vec();
    match data {
        None => body.push(b'0'),
        Some(d) => {
            body.push(b'1');
            body.extend(hexn(d.len() as u32, 4));
            body.extend_from_slice(d);
        }
    }
    let mut p = vec![ptype];
    p.extend_from_slice(&body);
    p.extend_from_slice(&checksum(&body));
    if nul {
        p.push(0);
    }
    p
}

pub fn simple(ptype: u8, st: u8) -> Vec<u8> {
    packet(ptype, st, None, false)
}

pub fn data_packet(st: u8, total: usize, num: usize, raw: &[u8]) -> Vec<u8> {
    let mut d = hexn(total as u32, 4);
    d.extend(hexn(num as u32, 4));
    d.extend(escape(raw));
    packet(0x02, st, Some(&d), false)
}

pub fn ack() -> Vec<u8> {
    simple(0x06, 0x00)
}
pub fn ack_reconnect() -> Vec<u8> {
    simple(0x06, 0x03)
}
pub fn roleswap() -> Vec<u8> {
    simple(0x03, 0x00)
}
pub fn term_ok() -> Vec<u8> {
    simple(0x18, 0x00)
}
pub fn term_err() -> Vec<u8> {
    simple(0x18, 0x04)
}
pub fn nak04() -> Vec<u8> {
    simple(0x15, 0x04)
}
pub fn cmd_timeout() -> Vec<u8> {
    packet(0x01, 0x06, Some(b"0000000000000400000000000010"), false)
}
pub fn fls0_announce() -> Vec<u8> {
    packet(0x01, 0x50, Some(b"008000010000000000000400fls0"), false)
}

fn parse_hex(s: &[u8]) -> R<usize> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|t| usize::from_str_radix(t, 16).ok())
        .ok_or_else(|| Fail::Proto(format!("bad hex {:?}", String::from_utf8_lossy(s))))
}

/// -> (type, subtype, data). Checks the checksum.
pub fn parse(p: &[u8]) -> R<(u8, u8, Option<Vec<u8>>)> {
    if p.len() < 6 {
        return proto(format!("short packet {:?}", show(p)));
    }
    let (t, st) = (p[0], parse_hex(&p[1..3])? as u8);
    let (end, data) = if p[3] == b'0' {
        (4, None)
    } else {
        let size = parse_hex(&p[4..8])?;
        let end = 8 + size;
        if p.len() < end + 2 {
            return proto(format!("short packet type {t:02X} st {st:02X}"));
        }
        (end, Some(p[8..end].to_vec()))
    };
    if p.len() < end + 2 || p[end..end + 2] != checksum(&p[1..end]) {
        return proto(format!("bad checksum in packet type {t:02X} st {st:02X}"));
    }
    Ok((t, st, data))
}

pub fn sum16(raw: &[u8]) -> u16 {
    let s: u64 = raw.iter().map(|&b| b as u64).sum();
    (s.wrapping_neg() & 0xFFFF) as u16
}

pub fn show(b: &[u8]) -> String {
    b.iter()
        .map(|&c| if (0x20..0x7F).contains(&c) { (c as char).to_string() } else { format!("\\x{c:02x}") })
        .collect()
}

// ------------------------------------------------------------ transport

pub trait Transport {
    fn write(&mut self, data: &[u8]) -> R<()>;
    fn read(&mut self, n: usize, timeout: Duration) -> R<Vec<u8>>;
    /// The calc said 06 "0306D": it drops off USB and comes back. Wait for it and reopen.
    fn reconnect(&mut self) -> R<()>;
    /// Takes whatever the calc still has to say from before, and forgets it. Returns how many bytes that was.
    fn drain(&mut self) -> R<usize> {
        Ok(0)
    }
    /// The flasher was already running when this session opened (there's no reconnect to notice it by).
    fn flasher_is_up(&mut self) {}
    /// How long reconnect waits (BACK_WITHIN unless told otherwise).
    fn set_back_within(&mut self, _d: Duration) {}
    /// Sends `data` as one transfer without asking the calc anything first. Only for the OS ERROR rescue,
    /// where the bootcode's two USB buffers are the same memory and every extra command gets in the way.
    fn write_blind(&mut self, data: &[u8]) -> R<()> {
        self.write(data)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(String),
    Version(String),
    Model(String),
    /// The image chosen for this calc, before any write.
    Image(String),
    /// The storage area is about to be erased. The OS is still the old one until WriteStarted.
    WipeStarted,
    WriteStarted,
    Progress(usize, usize),
    Verified,
}

/// One USB command, tried up to 3 more times if the computer's side of it fails (Gone: the transfer broke, not the
/// calc saying no). Illusionary's first clean Windows flash (0.5.0) had 7 single drops, each saved by one retry;
/// without it each would have cut the write. If a write had in fact got through, the calc sees a bad packet and
/// says so; that stops the job, which it would have anyway.
pub fn usb_retry(what: &str, wait: Duration, once: &mut dyn FnMut() -> R<()>) -> R<()> {
    const RETRIES: u32 = 3;
    let first = match once() {
        Err(Fail::Gone(first)) => first,
        r => return r,
    };
    let mut r = Err(Fail::Gone(first.clone()));
    for k in 1..=RETRIES {
        std::thread::sleep(wait);
        crate::log::line(&format!("{what}: retry {k}/{RETRIES}"));
        r = once();
        match &r {
            Ok(()) => {
                crate::log::line(&format!("{what}: retry {k} worked"));
                return r;
            }
            Err(Fail::Gone(_)) if k < RETRIES => {}
            Err(e) => {
                crate::log::line(&format!("{what}: retry {k} failed ({e}); giving up, first: {first}"));
                return r;
            }
        }
    }
    r
}

/// How long to go on trying to open the calc once it's back on USB.
#[cfg(any(target_os = "linux", windows))]
pub const REOPEN_WITHIN: Duration = Duration::from_secs(15);

/// Opens the calc after it came back. In the middle of a write its flash is erased by now, so one failed open
/// (the device node isn't ready, its permissions aren't set yet, another program is looking at the new disk) must
/// not end the job.
pub fn reopen<T>(within: Duration, every: Duration, open: &mut dyn FnMut() -> R<T>) -> R<T> {
    let t0 = std::time::Instant::now();
    loop {
        match open() {
            Ok(t) => return Ok(t),
            Err(e) if t0.elapsed() >= within => return Err(e),
            Err(e) => crate::log::line(&format!("reopen: {e}; trying again")),
        }
        std::thread::sleep(every);
    }
}

// ------------------------------------------------------------ the sequence

fn expect(tr: &mut dyn Transport, want: &[u8], what: &str) -> R<()> {
    let got = tr.read(want.len(), READ_TIMEOUT)?;
    if got != want {
        return proto(format!("{what}: calc answered {:?}, expected {:?}", show(&got), show(want)));
    }
    Ok(())
}

/// Puts where it happened in front of a transport error, so the log says which packet failed.
fn at(what: &str) -> impl Fn(Fail) -> Fail + '_ {
    move |f| match f {
        Fail::Proto(s) => Fail::Proto(format!("{what}: {s}")),
        Fail::Gone(s) => Fail::Gone(format!("{what}: {s}")),
        f => f,
    }
}

fn ack_or_reconnect(tr: &mut dyn Transport, what: &str) -> R<()> {
    let mut got = tr.read(6, READ_TIMEOUT).map_err(at(what))?;
    if got == ack_reconnect() {
        crate::log::line(&format!("{what}: calc asked to reconnect"));
        tr.reconnect().map_err(at(what))?;
        crate::log::line(&format!("{what}: reconnected"));
        got = tr.read(6, READ_TIMEOUT).map_err(at(what))?;
    }
    if got != ack() {
        return proto(format!("{what}: calc answered {:?}", show(&got)));
    }
    Ok(())
}

/// Handshake + device info. Returns the OS version (None if the calc skipped device info) and whether
/// CASIO's flasher is already running: a try that failed on "last flasher packet" (plain ACK instead of
/// 0306D) leaves the calc back on USB as 000000000001 running it, and the flasher answers 0A with
/// 15 "0406C" (the read-back sends 0A and ignores that reply). Then the upload is skipped; the read-back
/// checks every packet, so a calc that isn't really in the flasher fails there, before any write.
pub fn stage_info(tr: &mut dyn Transport, ev: &mut dyn FnMut(Event)) -> R<(Option<String>, bool)> {
    tr.write(&simple(0x05, 0x00))?;
    let mut got = tr.read(6, READ_TIMEOUT)?;
    if got != ack() && got != nak04() {
        // An answer to something else: a reply nobody fetched when an earlier session broke off. Every later answer would
        // be one behind, in every new try too. Those go, and the calc is asked once more.
        let n = tr.drain()?;
        crate::log::line(&format!("check: calc answered {:?}, then {n} more bytes; asking again", show(&got)));
        tr.write(&simple(0x05, 0x00))?;
        got = tr.read(6, READ_TIMEOUT)?;
    }
    if got == nak04() {
        return Err(Fail::OsErrorMode);
    }
    if got != ack() {
        return proto(format!("check: calc answered {:?}, expected {:?}", show(&got), show(&ack())));
    }
    // 07 -> ACK or 15 "0406C"; 0A -> ACK or 06 "07069" (what the official app accepts).
    for (st, alt) in [(0x07u8, nak04()), (0x0A, simple(0x06, 0x07))] {
        tr.write(&simple(0x01, st))?;
        let got = tr.read(6, READ_TIMEOUT)?;
        if st == 0x0A && got == nak04() {
            ev(Event::Status("the flasher is already running (left by an earlier try), skipping the upload".into()));
            return Ok((None, true));
        }
        if got != ack() && got != alt {
            return proto(format!("command {st:02X}: calc answered {:?}", show(&got)));
        }
    }
    tr.write(&cmd_timeout())?;
    let got = tr.read(6, READ_TIMEOUT)?;
    if got != ack() {
        ev(Event::Status(format!("command 06 -> {:?}, skipping device info like the official app", show(&got))));
        return Ok((None, false));
    }
    tr.write(&simple(0x01, 0x01))?;
    let reply = tr.read(198, READ_TIMEOUT)?;
    let (t, st, d) = parse(&reply)?;
    let d = d.unwrap_or_default();
    if (t, st, d.len()) != (0x06, 0x02, 188) {
        return proto(format!("device info: unexpected reply {:?}", show(&reply[..8.min(reply.len())])));
    }
    let ver = String::from_utf8_lossy(&d[0x60..0x6A]).into_owned();
    ev(Event::Version(ver.clone()));
    Ok((Some(ver), false))
}

pub fn stage_upload(tr: &mut dyn Transport, flasher: &[u8], ev: &mut dyn FnMut(Event)) -> R<()> {
    let mut head = hexn(FLASHER_SIZE as u32, 8);
    head.extend(hexn(LOAD_ADDR, 8));
    head.extend(hexn(LOAD_ADDR, 8));
    tr.write(&packet(0x01, 0x56, Some(&head), true))?;
    expect(tr, &ack(), "upload command")?;
    let total = flasher.len().div_ceil(CHUNK);
    for num in 1..=total {
        let lo = (num - 1) * CHUNK;
        let hi = (num * CHUNK).min(flasher.len());
        tr.write(&data_packet(0x56, total, num, &flasher[lo..hi]))?;
        if num < total {
            expect(tr, &ack(), &format!("flasher packet {num}"))?;
        }
    }
    expect(tr, &ack_reconnect(), "last flasher packet")?;
    ev(Event::Status("flasher uploaded, waiting for the calc to come back on USB".into()));
    tr.reconnect()?;
    expect(tr, &ack(), "after reconnect")
}

pub fn stage_readback(tr: &mut dyn Transport, ev: &mut dyn FnMut(Event)) -> R<Vec<u8>> {
    tr.write(&simple(0x01, 0x0A))?;
    tr.read(6, READ_TIMEOUT)?; // the official app ignores this reply
    tr.write(&simple(0x01, 0x4F))?;
    expect(tr, &ack(), "command 4F")?;
    tr.write(&roleswap())?;
    expect(tr, &fls0_announce(), "fls0 announce")?;
    tr.write(&ack())?;
    let mut boot = Vec::with_capacity(BOOT_READ);
    for i in 0..256 {
        let head = tr.read(8, READ_TIMEOUT)?;
        if &head[..4] != b"\x02501" {
            return proto(format!("readback packet {}: header {:?}", i + 1, show(&head)));
        }
        let rest = tr.read(parse_hex(&head[4..8])? + 2, READ_TIMEOUT)?;
        let mut full = head.clone();
        full.extend_from_slice(&rest);
        let (_, _, d) = parse(&full)?;
        let d = d.unwrap_or_default();
        if d.len() < 8 {
            return proto(format!("readback packet {}: too short", i + 1));
        }
        boot.extend(unescape(&d[8..])?);
        tr.write(&ack())?;
    }
    expect(tr, &roleswap(), "end of readback")?;
    if boot.len() != BOOT_READ {
        return proto(format!("readback gave {:#x} bytes, expected {:#x}", boot.len(), BOOT_READ));
    }
    ev(Event::Status("read back the first 64 KiB of flash".into()));
    Ok(boot)
}

#[derive(Default, Clone)]
pub struct CheckOpts {
    pub allow_boot_mismatch: bool,
    pub allow_model_mismatch: bool,
    pub expect_version: Option<String>,
}

/// Port of check_before_write(). Mutates `img`: copies the calc's 6-byte ID in, like the official app.
pub fn check_before_write(
    img: &mut [u8],
    boot: &[u8],
    dev_ver: Option<&str>,
    o: &CheckOpts,
    ev: &mut dyn FnMut(Event),
) -> R<()> {
    let cid = &boot[ID_IN_BOOT..ID_IN_BOOT + 6];
    if !matches!(&cid[..3], b"875" | b"876" | b"877") {
        return Err(Fail::Refused(format!("calc model ID {:?} is not 875/876/877", show(cid))));
    }
    if let Some(want) = &o.expect_version {
        let got = dev_ver.unwrap_or("None");
        if !got.starts_with(want.as_str()) {
            return Err(Fail::Refused(format!("calc OS version {got} is not {want}")));
        }
    }
    if img[ID_IN_IMAGE..ID_IN_IMAGE + 3] != cid[..3] {
        let msg = format!(
            "image model ID {:?} does not match the calc's {:?}",
            show(&img[ID_IN_IMAGE..ID_IN_IMAGE + 6]),
            show(cid)
        );
        if !o.allow_model_mismatch {
            return Err(Fail::Refused(msg));
        }
        ev(Event::Status(format!("WARNING: {msg}")));
    }
    if img[..BOOT_READ] != boot[..] {
        let diff = img[..BOOT_READ].iter().zip(boot).filter(|(a, b)| a != b).count();
        let msg = format!("image's first 64 KiB differs from the calc's in {diff} bytes");
        if !o.allow_boot_mismatch {
            return Err(Fail::Refused(format!("{msg} (image is not a dump of this calc)")));
        }
        ev(Event::Status(format!("note: {msg} (expected: the image carries CASIO's bootcode, never written)")));
    }
    if img[ID_IN_IMAGE..ID_IN_IMAGE + 6] != *cid {
        ev(Event::Status(format!("writing the calc's ID {:?} into the image at {ID_IN_IMAGE:#x}", show(cid))));
        img[ID_IN_IMAGE..ID_IN_IMAGE + 6].copy_from_slice(cid);
    }
    Ok(())
}

/// load_image()'s check: the right size and a version string at 0x20020.
pub fn check_image(img: &[u8]) -> R<()> {
    if img.len() != OS_END {
        return proto(format!("image is {:#x} bytes, need {OS_END:#x}", img.len()));
    }
    let v = &img[VER_IN_IMAGE..VER_IN_IMAGE + 10];
    if v[2] != b'.' || v[5] != b'.' {
        return proto(format!("no OS version string at {VER_IN_IMAGE:#x} in the image: {:?}", show(v)));
    }
    Ok(())
}

/// What to write in one flasher session.
pub struct Write {
    pub img: Vec<u8>,
    /// Blank the storage area first: the image keeps its files in another layout than the calc's now.
    pub wipe: bool,
}

impl Write {
    /// Only the OS; the files on the calc stay.
    pub fn os(img: Vec<u8>) -> Write {
        Write { img, wipe: false }
    }
}

/// Writes `data` at `addr` and has the calc check it (57, data packets, 58), up to 3 times.
/// `done`/`all` place this region's packets in the whole job's progress.
fn write_region(tr: &mut dyn Transport, data: &[u8], addr: u32, what: &str, done: usize, all: usize, ev: &mut dyn FnMut(Event)) -> R<()> {
    let total = data.len() / CHUNK;
    let mut head = hexn(data.len() as u32, 8);
    head.extend(hexn(addr, 8));
    for attempt in 1..=3 {
        crate::log::line(&format!("write {what}, attempt {attempt}: {total} packets at {addr:08X}"));
        tr.write(&packet(0x01, 0x57, Some(&head), true)).map_err(at("write command"))?;
        ack_or_reconnect(tr, "write command")?;
        for num in 1..=total {
            tr.write(&data_packet(0x57, total, num, &data[(num - 1) * CHUNK..num * CHUNK]))
                .map_err(at(&format!("{what} packet {num}/{total}")))?;
            ack_or_reconnect(tr, &format!("{what} packet {num}/{total}"))?;
            ev(Event::Progress(done + num, all));
        }
        let mut verify = head.clone();
        verify.extend(hexn(sum16(data) as u32, 4));
        tr.write(&packet(0x01, 0x58, Some(&verify), true)).map_err(at("verify"))?;
        if tr.read(6, VERIFY_TIMEOUT).map_err(at("verify"))? == ack() {
            return Ok(());
        }
        ev(Event::Status(format!("verify failed on attempt {attempt}")));
    }
    Err(Fail::Rejected)
}

/// The whole write in one session: the storage area (0xFF) if asked, then the OS. The storage goes first:
/// cut off there, the calc still starts its old OS, which formats the empty storage by itself.
pub fn stage_write(tr: &mut dyn Transport, w: &Write, ev: &mut dyn FnMut(Event)) -> R<()> {
    let os = &w.img[OS_START..OS_END];
    let before = if w.wipe { USER_LEN / CHUNK } else { 0 };
    let all = before + os.len() / CHUNK;
    if w.wipe {
        ev(Event::WipeStarted);
        tr.set_back_within(BACK_WITHIN_WIPE);
        write_region(tr, &vec![0xFF; USER_LEN], USER_ADDR, "storage", 0, all, ev)?;
        tr.set_back_within(BACK_WITHIN);
        ev(Event::Status("the storage is blank, the calc checked it".into()));
    }
    ev(Event::WriteStarted);
    write_region(tr, os, FLASH_ADDR, "OS", before, all, ev)?;
    // The calc has the whole OS and has checked it. If the goodbye doesn't get through, that's still a good write,
    // not a calc without an OS.
    if let Err(e) = tr.write(&term_ok()) {
        ev(Event::Status(format!("the write is complete and checked, but the calc didn't take the last packet ({e})")));
    }
    ev(Event::Verified);
    Ok(())
}

/// Does the calc's memory at `addr` hold `len` bytes that sum to `sum`? The flasher's verify command (58)
/// answers this for any range without writing: it adds up what's there and says ACK or 15 "0406C"
/// (its code at 8C0DF418, run on real images in an SH4 interpreter: see REPORT-storage1.md).
pub fn ask_sum(tr: &mut dyn Transport, addr: u32, len: usize, sum: u16) -> R<bool> {
    let mut d = hexn(len as u32, 8);
    d.extend(hexn(addr, 8));
    d.extend(hexn(sum as u32, 4));
    tr.write(&packet(0x01, 0x58, Some(&d), true)).map_err(at("layout check"))?;
    let got = tr.read(6, VERIFY_TIMEOUT).map_err(at("layout check"))?;
    if got == ack() {
        Ok(true)
    } else if got == nak04() {
        Ok(false)
    } else {
        proto(format!("layout check: calc answered {:?}", show(&got)))
    }
}

/// OS ERROR rescue (CG100-KNOWLEDGE 27 and 31). After any USB session the bootcode's OS ERROR screen gives
/// both directions the same buffer and reads its own replies, so nothing can be flashed. This sends the
/// opening check, then the upload command and 16 bytes of code in one transfer: the code clears the two stale
/// pointers (8C04A59C, 8C04A5A0) and stops. After RESTART the screen's USB works and a normal write goes
/// through. Nothing is written to flash. No reads: they would take bytes out of the shared buffer.
pub fn unstick(tr: &mut dyn Transport) -> R<()> {
    tr.write_blind(&simple(0x05, 0x00))?;
    std::thread::sleep(Duration::from_millis(400));
    tr.write_blind(&unstick_blob())
}

pub fn unstick_blob() -> Vec<u8> {
    // mov.l @(8,pc),r1; mov #0,r0; mov.l r0,@r1; mov.l r0,@(4,r1); bra . ; nop; .long 0xAC04A59C
    const CODE: [u8; 16] = [0xD1, 0x02, 0xE0, 0x00, 0x21, 0x02, 0x11, 0x01, 0xAF, 0xFE, 0x00, 0x09, 0xAC, 0x04, 0xA5, 0x9C];
    let mut head = hexn(CODE.len() as u32, 8);
    head.extend(hexn(LOAD_ADDR, 8));
    head.extend(hexn(LOAD_ADDR, 8));
    let mut b = packet(0x01, 0x56, Some(&head), false);
    b.extend(data_packet(0x56, 1, 1, &CODE));
    b
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    Info,
    Readback,
    Write,
}

/// What `run` hands the chooser once it knows the calc: the open session, its OS version and first 64 KiB.
/// The chooser may ask the calc more (ask_sum) and returns what to write (image checked, ID copied in),
/// or refuses.
pub type Chooser<'a> = dyn FnMut(&mut dyn Transport, Option<&str>, &[u8], &mut dyn FnMut(Event)) -> R<Write> + 'a;

/// Port of run(). On any failure sends 18 "0406C" like the original.
pub fn run(
    tr: &mut dyn Transport,
    stage: Stage,
    flasher: &[u8],
    choose: &mut Chooser,
    ev: &mut dyn FnMut(Event),
) -> R<(Option<String>, Option<Vec<u8>>)> {
    let res = (|| {
        let (ver, flasher_up) = stage_info(tr, ev)?;
        if stage == Stage::Info {
            tr.write(&term_ok())?;
            return Ok((ver, None));
        }
        if flasher_up {
            tr.flasher_is_up();
        } else {
            stage_upload(tr, flasher, ev)?;
        }
        let boot = stage_readback(tr, ev)?;
        ev(Event::Model(String::from_utf8_lossy(&boot[ID_IN_BOOT..ID_IN_BOOT + 3]).into_owned()));
        let w = choose(tr, ver.as_deref(), &boot, ev)?;
        if stage == Stage::Readback {
            tr.write(&term_ok())?;
            return Ok((ver, Some(boot)));
        }
        stage_write(tr, &w, ev)?;
        Ok((ver, Some(boot)))
    })();
    if res.is_err() {
        let _ = tr.write(&term_err());
    }
    res
}

// ------------------------------------------------------------ mock calc

struct Wr {
    addr: u32,
    size: usize,
    got: Vec<u8>,
    n: usize,
}

/// Behaves the way the official app expects the calc to behave. Checks every packet.
pub struct MockCalc {
    pub flash: Vec<u8>,
    version: Vec<u8>,
    reconnect_at: HashSet<usize>,
    out: Vec<u8>,
    pub writes: Vec<Vec<u8>>,
    need_reconnect: bool,
    pub upload: Vec<u8>,
    wr: Option<Wr>,
    had_wr: bool,
    dump_num: Option<usize>,
    pub written: bool,
    pub verified: bool,
    /// Answer the check like the bootcode's OS ERROR screen does.
    pub os_error: bool,
    /// Simulate the cable being pulled after this many packets of a region (the OS, unless unplug_in says so).
    pub unplug_after: Option<usize>,
    pub unplug_in: u32,
    /// Every region written and checked, in order: (address, bytes).
    pub regions: Vec<(u32, usize)>,
    /// Like a flasher that doesn't do range checks: every 58 without a write before it gets this answer.
    pub blind_58: Option<Vec<u8>>,
    /// CASIO's flasher is already running (left by an earlier try): 0A answers 15 "0406C".
    pub flasher_running: bool,
    /// The cable comes out right after the calc has checked the OS: the last packet (18) fails.
    pub gone_at_end: bool,
}

impl MockCalc {
    pub fn new(flash: Vec<u8>, version: &[u8], reconnect_at: &[usize]) -> Self {
        MockCalc {
            flash,
            version: version.to_vec(),
            reconnect_at: reconnect_at.iter().copied().collect(),
            out: vec![],
            writes: vec![],
            need_reconnect: false,
            upload: vec![],
            wr: None,
            had_wr: false,
            dump_num: None,
            written: false,
            verified: false,
            os_error: false,
            unplug_after: None,
            unplug_in: FLASH_ADDR,
            regions: vec![],
            blind_58: None,
            flasher_running: false,
            gone_at_end: false,
        }
    }

    /// A reply that nobody fetched, from before this session.
    pub fn left_over(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
    }

    pub fn has_wr(&self) -> bool {
        self.wr.is_some() || self.had_wr
    }

    fn ackq(&mut self, reconnect: bool) {
        if reconnect {
            self.out.extend(ack_reconnect());
            self.need_reconnect = true;
        } else {
            self.out.extend(ack());
        }
    }

    fn send_dump(&mut self) {
        let n = self.dump_num.unwrap();
        if n == 256 {
            self.out.extend(roleswap());
            self.dump_num = None;
            return;
        }
        let o = n * 0x100;
        self.dump_num = Some(n + 1);
        let pk = data_packet(0x50, 256, n + 1, &self.flash[o..o + 0x100]);
        self.out.extend(pk);
    }

    /// The calc's flash from a P2 address; past the end of a short test image it's blank.
    fn mem_sum(&self, addr: u32, len: usize) -> u16 {
        let a = (addr - 0xA000_0000) as usize;
        let have = &self.flash[a.min(self.flash.len())..(a + len).min(self.flash.len())];
        sum16(have).wrapping_sub(((len - have.len()) as u16).wrapping_mul(0xFF))
    }

    /// Past the end of a short test image the mock has nowhere to keep what was written: use the packets.
    fn mem_sum_or_got(&self, full: bool, addr: u32, len: usize) -> u16 {
        let end = (addr - 0xA000_0000) as usize + len;
        match &self.wr {
            Some(w) if full && end > self.flash.len() => sum16(&w.got),
            _ => self.mem_sum(addr, len),
        }
    }

    fn put(&mut self, addr: u32, data: &[u8]) {
        let a = (addr - 0xA000_0000) as usize;
        if a < self.flash.len() {
            let n = data.len().min(self.flash.len() - a);
            self.flash[a..a + n].copy_from_slice(&data[..n]);
        }
    }

    fn hex_at(d: &[u8], i: usize, n: usize) -> usize {
        parse_hex(&d[i..i + n]).unwrap()
    }
}

impl Transport for MockCalc {
    fn drain(&mut self) -> R<usize> {
        Ok(std::mem::take(&mut self.out).len())
    }

    fn reconnect(&mut self) -> R<()> {
        if !self.need_reconnect {
            return proto("mock: reconnect without 0306D".into());
        }
        self.need_reconnect = false;
        self.out.extend(ack());
        Ok(())
    }

    fn read(&mut self, n: usize, _t: Duration) -> R<Vec<u8>> {
        if self.need_reconnect && self.out.is_empty() {
            return proto("mock: read before reconnect".into());
        }
        if self.out.len() < n {
            if self.unplug_after.is_some() && self.wr.as_ref().is_some_and(|w| w.addr == self.unplug_in && Some(w.n) == self.unplug_after) {
                return Err(Fail::Gone("mock: cable pulled".into()));
            }
            return proto(format!("mock: timeout, sender wanted {n} bytes, {} queued", self.out.len()));
        }
        Ok(self.out.drain(..n).collect())
    }

    fn write(&mut self, data: &[u8]) -> R<()> {
        if self.need_reconnect {
            return proto("mock: write before reconnect".into());
        }
        self.writes.push(data.to_vec());
        let (t, st, d) = parse(data)?;
        let d = d.unwrap_or_default();
        match (t, st) {
            (0x05, _) => {
                if self.os_error {
                    self.out.extend(nak04());
                } else {
                    self.ackq(false)
                }
            }
            (0x18, _) if self.gone_at_end && self.verified => return Err(Fail::Gone("mock: cable pulled".into())),
            (0x18, _) => {}
            (0x06, _) => {
                if self.dump_num.is_none() {
                    return proto("mock: unexpected ACK from sender".into());
                }
                self.send_dump();
            }
            (0x03, _) => {
                self.out.extend(fls0_announce());
                self.dump_num = Some(0);
            }
            (0x01, 0x01) => {
                let mut body = vec![0xFFu8; 188];
                body[0x60..0x6A].copy_from_slice(&self.version);
                self.out.extend(packet(0x06, 0x02, Some(&body), false));
            }
            (0x01, 0x0A) if self.flasher_running => self.out.extend(nak04()),
            (0x01, 0x0A) => self.out.extend(simple(0x06, 0x07)), // what the real calc answered on 27 Nov
            (0x01, 0x06 | 0x07 | 0x4F) => self.ackq(false),
            (0x01, 0x56) => {
                let (size, load, start) = (Self::hex_at(&d, 0, 8), Self::hex_at(&d, 8, 8), Self::hex_at(&d, 16, 8));
                assert_eq!((size, load as u32, start as u32), (FLASHER_SIZE, LOAD_ADDR, LOAD_ADDR));
                self.ackq(false);
            }
            (0x02, 0x56) => {
                let (total, num) = (Self::hex_at(&d, 0, 4), Self::hex_at(&d, 4, 4));
                self.upload.extend(unescape(&d[8..])?);
                self.ackq(num == total);
            }
            (0x01, 0x57) => {
                let (size, addr) = (Self::hex_at(&d, 0, 8), Self::hex_at(&d, 8, 8));
                assert!([(FLASH_ADDR, OS_END - OS_START), (USER_ADDR, USER_LEN)].contains(&(addr as u32, size)));
                // The flasher erases the whole range before it takes the first packet.
                self.put(addr as u32, &vec![0xFF; size]);
                self.wr = Some(Wr { addr: addr as u32, size, got: vec![], n: 0 });
                self.ackq(false);
            }
            (0x02, 0x57) => {
                let (total, num) = (Self::hex_at(&d, 0, 4), Self::hex_at(&d, 4, 4));
                let raw = unescape(&d[8..])?;
                let wr = self.wr.as_mut().unwrap();
                assert!(raw.len() == CHUNK && num == wr.n + 1 && total == wr.size / CHUNK);
                wr.n = num;
                let to = wr.addr + ((num - 1) * CHUNK) as u32;
                let here = wr.addr == self.unplug_in;
                wr.got.extend(&raw);
                // "CASIOWIN" goes in last, so an OS that was cut off never starts.
                let skip = if to == FLASH_ADDR { 8 } else { 0 };
                self.put(to + skip as u32, &raw[skip..]);
                if here && self.unplug_after == Some(num) {
                    return Ok(()); // no answer: the cable is out
                }
                if num == total {
                    let w = self.wr.as_ref().unwrap();
                    let (addr, first) = (w.addr, w.got[..8].to_vec());
                    self.put(addr, &first);
                }
                let rc = self.reconnect_at.contains(&num);
                self.ackq(rc);
            }
            (0x01, 0x58) => {
                let (size, addr, s) = (Self::hex_at(&d, 0, 8), Self::hex_at(&d, 8, 8), Self::hex_at(&d, 16, 4));
                let full = self.wr.as_ref().is_some_and(|w| (w.addr, w.size, w.got.len()) == (addr as u32, size, size));
                if let (false, Some(b)) = (full, &self.blind_58) {
                    self.out.extend(b.clone());
                    return Ok(());
                }
                if self.mem_sum_or_got(full, addr as u32, size) == s as u16 {
                    if full {
                        self.regions.push((addr as u32, size));
                        if addr as u32 == FLASH_ADDR {
                            self.written = true;
                            self.verified = true;
                        }
                        self.wr = None;
                        self.had_wr = true;
                    }
                    self.ackq(false);
                } else {
                    self.out.extend(nak04());
                }
            }
            _ => return proto(format!("mock: unexpected packet type {t:02X} st {st:02X}")),
        }
        Ok(())
    }
}

/// The packet stream a run wrote, framed (BE32 length + bytes), for byte-for-byte comparison.
pub fn framed(writes: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![];
    for w in writes {
        out.extend((w.len() as u32).to_be_bytes());
        out.extend(w);
    }
    out
}
