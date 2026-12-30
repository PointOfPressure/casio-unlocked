//! Offline selftest. Mirrors `cg100_restore.py selftest` and adds the installer's own paths.
//! Prints a SHA-256 of every packet stream so tools/selftest-parity.sh can compare with Python byte for byte.

use crate::apps;
use crate::job::{self, Job, Msg, Why};
use crate::payload::{self, Action, Kit};
use crate::proto::*;
use sha2::{Digest, Sha256};

fn hexsum(d: &[u8]) -> String {
    Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()
}

/// Jailbreak images, then the stock images Restore writes. Same order as tools/py_packets.py.
const IMAGES: [&str; 6] = ["os-2.00-cu-875.bin", "os-2.20-cu-876.bin", "os-2.00-stock-875.bin", "os-2.20-stock-876.bin", "os-2.20-cu-875.bin", "os-2.20-stock-875.bin"];

/// CASIO's OS checksum (CG100-KNOWLEDGE 18/19): (stored, computed).
fn os_checksum(img: &[u8]) -> (u32, u32) {
    let sum = |r: std::ops::Range<usize>| img[r].iter().fold(0u32, |a, &b| a.wrapping_add(b as u32));
    let k = if &img[VER_IN_IMAGE..VER_IN_IMAGE + 10] == b"02.00.0000" { 0x2FD0 } else { 0x0FF0 };
    let got = sum(0x20000..0xB20000).wrapping_add(sum(0xB5FEF0..0xB5FFF8)).wrapping_add(k);
    (u32::from_be_bytes(img[0xB5FFF8..0xB5FFFC].try_into().unwrap()), got)
}

pub fn run(capture: Option<&str>, dump_dir: Option<&str>) -> i32 {
    let mut ok = true;
    let mut check = |name: &str, cond: bool, detail: String| {
        ok &= cond;
        println!("{:<56} {} {}", name, if cond { "ok" } else { "FAIL" }, detail);
    };
    // While working on them; the whole test never says "PART".
    if dump_dir.is_none() && std::env::args().any(|a| a == "--only-notes") {
        notes_checks(&mut check);
        println!("SELFTEST PART {}", if ok { "PASSED" } else { "FAILED" });
        return !ok as i32;
    }

    for (va, text) in [
        (0x18u8, "00070"),
        (0x01, "4F056"),
        (0x06, "0306D"),
        (0x01, "0A05F"),
        (0x15, "0406C"),
        (0x01, "07069"),
        (0x01, "0106F"),
    ] {
        let st = u8::from_str_radix(&text[..2], 16).unwrap();
        let mut want = vec![va];
        want.extend(text.as_bytes());
        check(&format!("template {va:02X} {text}"), simple(va, st) == want, String::new());
    }
    let all: Vec<u8> = (0..3).flat_map(|_| 0u8..=255).collect();
    check("escape round trip", unescape(&escape(&all)).unwrap() == all, String::new());

    let flasher = payload::get("flasher-bfd.bin").expect("flasher");
    check("flasher payload intact", flasher.len() == FLASHER_SIZE, String::new());
    let quiet = &mut |_e: Event| {};

    // --- every OS image: CASIO's checksum at 0xB5FFF8 holds (the calc stays in OS Update mode otherwise),
    // and each stock image differs from its jailbreak image only in the hook (+ that checksum).
    for name in IMAGES {
        let img = payload::get(name).expect("image");
        let (want, got) = os_checksum(&img);
        check(&format!("{name}: OS checksum {got:08X}"), want == got, String::new());
    }
    // Model 875 on 02.20: the 876 kit's 02.20 images with only the model ID changed (FL74). It sits outside CASIO's
    // checksum, and the calc's own ID replaces it before any write.
    for (n875, n876) in [("os-2.20-cu-875.bin", "os-2.20-cu-876.bin"), ("os-2.20-stock-875.bin", "os-2.20-stock-876.bin")] {
        let (a, b) = (payload::get(n875).expect("image"), payload::get(n876).expect("image"));
        let id = ID_IN_IMAGE..ID_IN_IMAGE + 6;
        let only_id = a.len() == b.len() && a.iter().zip(&b).enumerate().all(|(i, (x, y))| x == y || id.contains(&i));
        check(&format!("{n875}: = {n876} but model ID 875"), only_id && &a[ID_IN_IMAGE..ID_IN_IMAGE + 3] == b"875", String::new());
    }
    for k in Kit::ALL {
        let (jb, st) = (payload::get(k.image()).unwrap(), payload::get(k.stock_image().unwrap()).unwrap());
        let diff: Vec<usize> = (0..OS_END).filter(|&i| jb[i] != st[i]).collect();
        // What cu-loader's tools/make-os.py changes, and nothing else: the hook in the start-up, its code at 0xB00000 and
        // 0xB01000, the words that point SHIFT AC and Auto Power Off there, and for the straight start the word before the
        // first screen, the fill byte at waking, the busy circle's one byte and the start-up's clearing loop.
        let sites: [(usize, usize); 7] = if k != Kit::M875 {
            [(0x3A468C, 12), (0x22D444, 4), (0x29C7F0, 4), (0x3A400C, 4), (0x7464F, 1), (0x72C893, 1), (0x2B5ABC, 16)]
        } else {
            [(0x33F690, 12), (0x1D295C, 4), (0x238B2C, 4), (0x33F038, 4), (0x73D57, 1), (0x6B50A7, 1), (0x251DF4, 16)]
        };
        let code = [(0xB00000, 0x400), (0xB01000, 0x1000), (0xB5FFF8, 4)];
        let allowed = |i: usize| sites.iter().chain(&code).any(|&(s, n)| (s..s + n).contains(&i));
        let hook_only = !diff.is_empty() && diff.iter().all(|&i| allowed(i));
        let outside: Vec<String> = diff.iter().filter(|&&i| !allowed(i)).take(8).map(|i| format!("{i:X}")).collect();
        check(&format!("{}: differs from jailbreak only in the hook, its code and 6 known places", k.stock_image().unwrap()), hook_only, format!("{} bytes{}", diff.len(), if outside.is_empty() { String::new() } else { format!("; outside {outside:?}") }));
    }

    // --- Python parity: same setup as cg100_restore.py's selftest, once per built-in image
    // (both jailbreak images, then both stock images for Restore).
    let mut first_writes: Option<Vec<Vec<u8>>> = None;
    for name in IMAGES {
        let mut img = payload::get(name).expect("image");
        let id: Vec<u8> = img[ID_IN_IMAGE..ID_IN_IMAGE + 6].to_vec();
        img[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(&id);
        let mut before = img.clone();
        before[OS_START..OS_END].fill(0xFF);
        let mut mock = MockCalc::new(before, b"02.00.0212", &[1, 777]);
        let src = img.clone();
        let mut choose = |_: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)| {
            let mut i = src.clone();
            check_before_write(&mut i, boot, ver, &CheckOpts::default(), ev)?;
            Ok(Write::os(i))
        };
        let r = super::proto::run(&mut mock, Stage::Write, &flasher, &mut choose, quiet);
        let boot = r.as_ref().ok().and_then(|(_, b)| b.clone());
        check(&format!("{name}: run ok"), r.is_ok(), r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        check(&format!("{name}: flasher arrived intact"), mock.upload == flasher, String::new());
        check(&format!("{name}: readback equals bootcode"), boot.as_deref() == Some(&img[..BOOT_READ]), String::new());
        check(&format!("{name}: verify command accepted"), mock.verified, String::new());
        check(&format!("{name}: flash now equals image"), mock.flash == img, String::new());
        check(&format!("{name}: ends with terminate"), mock.writes.last() == Some(&term_ok()), String::new());
        let fr = framed(&mock.writes);
        println!("PACKETS {name} {} {}", mock.writes.len(), hexsum(&fr));
        if let Some(d) = dump_dir {
            std::fs::write(format!("{d}/rust-{name}.packets"), &fr).expect("dump");
        }
        if first_writes.is_none() {
            first_writes = Some(mock.writes.clone());
        }
    }

    // --- foreign bootcode refused before any write (Python selftest's last mock check)
    {
        let img = payload::get("os-2.00-cu-875.bin").unwrap();
        let mut before = img.clone();
        before[OS_START..OS_END].fill(0xFF);
        let mut bad = MockCalc::new(before, b"02.00.0212", &[]);
        let mut wrong = img.clone();
        wrong[0x1234] ^= 0xFF;
        let mut choose = |_: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)| {
            let mut i = wrong.clone();
            check_before_write(&mut i, boot, ver, &CheckOpts::default(), ev)?;
            Ok(Write::os(i))
        };
        let r = super::proto::run(&mut bad, Stage::Write, &flasher, &mut choose, quiet);
        check("mock: foreign bootcode refused before any write", r.is_err() && !bad.written && !bad.has_wr(), String::new());
        check("mock: refusal ends with 18 0406C", bad.writes.last() == Some(&term_err()), String::new());
    }

    // --- the installer's own job, on realistic calcs (their bootcode is not the image's)
    let calc = |model: &[u8; 6], ver: &[u8]| {
        let mut flash = vec![0xFFu8; OS_END];
        flash[..BOOT_READ].fill(0x5A);
        flash[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(model);
        MockCalc::new(flash, ver, &[1, 2000])
    };
    let collect_as = |mock: &mut MockCalc, a: Action| {
        let mut msgs = vec![];
        job::flash(mock, Job::plain(a), true, &mut |m| msgs.push(m));
        msgs
    };
    let collect = |mock: &mut MockCalc| collect_as(mock, Action::Jailbreak);
    {
        let mut m = calc(b"876\0\0\xAA", b"02.00.0212");
        let msgs = collect(&mut m);
        let img = payload::get(Kit::M876.image()).unwrap();
        let id_ok = &m.flash[ID_IN_IMAGE..ID_IN_IMAGE + 6] == b"876\0\0\xAA";
        let os_ok = m.flash[OS_START..ID_IN_IMAGE] == img[OS_START..ID_IN_IMAGE]
            && m.flash[ID_IN_IMAGE + 6..OS_END] == img[ID_IN_IMAGE + 6..OS_END];
        check("job: 876 on 02.00.0212 -> 02.20 876 image", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M876)), format!("{:?}", msgs.last()));
        check("job: calc's ID copied in, rest of image exact", id_ok && os_ok && m.verified, String::new());
        let mut boot_area = vec![0xFFu8; OS_START];
        boot_area[..BOOT_READ].fill(0x5A);
        boot_area[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(b"876\0\0\xAA");
        check("job: bootcode area never written", m.flash[..OS_START] == boot_area[..], String::new());
        let lines_ok = msgs.iter().all(|x| Msg::parse(&x.line()).as_ref() == Some(x));
        check("job: helper lines round trip", lines_ok, String::new());
    }
    {
        let mut m = calc(b"876\0\0\xAA", b"02.20.0202");
        let msgs = collect(&mut m);
        check("job: 876 on 02.20.0202 -> 02.20 876 image", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M876)), String::new());
    }
    {
        // An earlier try left CASIO's flasher running: skip the upload, read back, write as usual.
        let mut m = calc(b"876\0\0\xAA", b"02.20.0202");
        m.flasher_running = true;
        let msgs = collect(&mut m);
        check("job: flasher already running -> no upload, 876 image written",
              msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M876)) && m.upload.is_empty() && m.verified,
              format!("{:?}", msgs.last()));
    }
    for v in [&b"02.00.0202"[..], b"02.00.2202"] {
        let mut m = calc(b"875\0\0U", v);
        let msgs = collect(&mut m);
        check(&format!("job: 875 on {} -> 02.00 875 image", String::from_utf8_lossy(v)),
              msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875)) && &m.flash[ID_IN_IMAGE..ID_IN_IMAGE + 6] == b"875\0\0U", String::new());
    }
    for (model, v) in [(b"875\0\0U", &b"02.92.2202"[..]), (b"875\0\0U", b"02.00.0212"), (b"877\0\0U", b"02.00.0202"), (b"XYZ\0\0U", b"02.00.0202")] {
        let mut m = calc(model, v);
        let msgs = collect(&mut m);
        let refused = matches!(msgs.last(), Some(Msg::Failed(Why::Refused, _)));
        check(&format!("job: {} on {} refused, nothing written", String::from_utf8_lossy(&model[..3]), String::from_utf8_lossy(v)),
              refused && !m.has_wr() && m.writes.last() == Some(&term_err()),
              match msgs.last() { Some(Msg::Failed(_, s)) => s.clone(), _ => String::new() });
    }
    {
        let mut m = calc(b"876\0\0\xAA", b"02.00.0212");
        m.os_error = true;
        let msgs = collect(&mut m);
        check("job: OS ERROR screen recognised", matches!(msgs.last(), Some(Msg::Failed(Why::OsError, _))), String::new());
    }
    {
        let mut m = calc(b"876\0\0\xAA", b"02.00.0212");
        m.unplug_after = Some(1065);
        let msgs = collect(&mut m);
        let cut = matches!(msgs.last(), Some(Msg::Failed(Why::CutOff, s)) if s.starts_with("36%"));
        check("job: cable pulled mid-write -> cut off at 36%", cut, format!("{:?}", msgs.last()));
    }

    // --- Restore stock OS: same rule, same protocol, CASIO's own image with the calc's ID
    let exact = |flash: &[u8], img: &[u8], id: &[u8]| {
        flash[OS_START..ID_IN_IMAGE] == img[OS_START..ID_IN_IMAGE]
            && flash[ID_IN_IMAGE..ID_IN_IMAGE + 6] == *id
            && flash[ID_IN_IMAGE + 6..OS_END] == img[ID_IN_IMAGE + 6..OS_END]
    };
    let boot_untouched = |flash: &[u8], id: &[u8]| {
        let mut b = vec![0xFFu8; OS_START];
        b[..BOOT_READ].fill(0x5A);
        b[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(id);
        flash[..OS_START] == b[..]
    };
    for v in [&b"02.20.2202"[..], b"02.20.0202", b"02.10.2202", b"02.10.0202"] {
        // Where CASIO's update took it, or would: its 02.20 + hook, never back to 02.00. The calc's ID differs from the
        // image's on purpose: the calc's own ID must be what lands.
        let (id, v8) = (b"875\0\0\xAA", String::from_utf8_lossy(v));
        let mut m = calc(id, v);
        let msgs = collect(&mut m);
        let img876 = payload::get(Kit::M876.image()).unwrap();
        check(&format!("job: 875 on {v8} -> 02.20 with the calc's ID, not 02.00"), msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875Os220)) && exact(&m.flash, &img876, id) && m.verified && boot_untouched(&m.flash, id), format!("{:?}", msgs.last()));
        check(&format!("job: 875 on {v8}: helper lines round trip"), msgs.iter().all(|x| Msg::parse(&x.line()).as_ref() == Some(x)), String::new());
    }
    let kits_ok = Kit::ALL.iter().all(|&k| Kit::from_image(k.image()) == Some(k) && Kit::from_image(k.stock_image().unwrap()) == Some(k) && k.storage_image().is_none_or(|n| Kit::from_image(n) == Some(k)) && Kit::from_tag(k.tag()) == k);
    check("kit: told apart by image name and helper tag", kits_ok, String::new());
    for (kit, id, ver) in [(Kit::M876, &b"876\0\0\xAA"[..], &b"02.20.0202"[..]), (Kit::M875, b"875\0\0U", b"02.00.0202"), (Kit::M875Os220, b"875\0\0U", b"02.20.2202")] {
        let tag = format!("{} on {}", kit.model(), String::from_utf8_lossy(ver));
        let (jb, st) = (payload::get(kit.image()).unwrap(), payload::get(kit.stock_image().unwrap()).unwrap());
        // jailbreak, then restore, then jailbreak again, on one mock calc (the hardware test order)
        let mut m = calc(id.try_into().unwrap(), ver);
        let a = collect(&mut m);
        let mut m2 = MockCalc::new(m.flash.clone(), ver, &[1, 2000]);
        let b = collect_as(&mut m2, Action::Restore);
        check(&format!("restore: {tag} -> stock {}", kit.os_label()), a.last() == Some(&Msg::Done(Action::Jailbreak, kit)) && b.last() == Some(&Msg::Done(Action::Restore, kit)), format!("{:?}", b.last()));
        check(&format!("restore: {tag}: flash is CASIO's OS + calc's ID"), exact(&m2.flash, &st, id) && m2.verified, String::new());
        check(&format!("restore: {tag}: hook gone, bootcode never written"), m2.flash[0xB00000..0xB00400].iter().all(|&x| x == 0xFF) && boot_untouched(&m2.flash, id), String::new());
        let img_line = b.iter().find_map(|x| match x { Msg::Ev(Event::Image(i)) => Some(i.clone()), _ => None });
        check(&format!("restore: {tag}: says which image"), img_line.as_deref() == kit.stock_image(), format!("{img_line:?}"));
        check(&format!("restore: {tag}: helper lines round trip"), b.iter().all(|x| Msg::parse(&x.line()).as_ref() == Some(x)), String::new());
        let mut m3 = MockCalc::new(m2.flash.clone(), ver, &[1, 2000]);
        let c = collect(&mut m3);
        check(&format!("restore: {tag}: jailbreak again works"), c.last() == Some(&Msg::Done(Action::Jailbreak, kit)) && exact(&m3.flash, &jb, id), String::new());
    }
    {
        let mut m = calc(b"875\0\0U", b"02.00.2202");
        let msgs = collect_as(&mut m, Action::Restore);
        check("restore: 875 on 02.00.2202 -> stock 02.00", msgs.last() == Some(&Msg::Done(Action::Restore, Kit::M875)), String::new());
        let mut m = calc(b"876\0\0\xAA", b"02.00.0212");
        let msgs = collect_as(&mut m, Action::Restore);
        check("restore: 876 on 02.00.0212 -> stock 02.20", msgs.last() == Some(&Msg::Done(Action::Restore, Kit::M876)), String::new());
    }
    for (model, v) in [(b"875\0\0U", &b"02.92.2202"[..]), (b"875\0\0U", b"02.00.0212"), (b"877\0\0U", b"02.00.0202"), (b"XYZ\0\0U", b"02.00.0202")] {
        let mut m = calc(model, v);
        let msgs = collect_as(&mut m, Action::Restore);
        let refused = matches!(msgs.last(), Some(Msg::Failed(Why::Refused, s)) if s.contains("bugs channel"));
        check(&format!("restore: {} on {} refused, nothing written", String::from_utf8_lossy(&model[..3]), String::from_utf8_lossy(v)),
              refused && !m.has_wr() && m.writes.last() == Some(&term_err()), String::new());
    }
    {
        let mut m = calc(b"876\0\0\xAA", b"02.20.0202");
        m.unplug_after = Some(1065);
        let msgs = collect_as(&mut m, Action::Restore);
        let cut = matches!(msgs.last(), Some(Msg::Failed(Why::CutOff, s)) if s.starts_with("36%"));
        check("restore: cable pulled mid-write -> cut off at 36%", cut, format!("{:?}", msgs.last()));
    }
    check("restore: no unproven image is offered", Kit::ALL.iter().all(|k| k.image_for(Action::Restore).is_ok_and(|n| n.contains("stock"))), String::new());

    for k in Kit::ALL {
        if k.storage_image().is_some() {
            storage_checks(k, &mut |name: &str, cond: bool, detail: String| check(&format!("{}: {name}", k.tag()), cond, detail));
        }
    }
    storage_fallback_checks(&mut check);
    // (it takes nothing but CASIO's own files, by their SHA-256: made-up ones are refused)
    for k in Kit::ALL.into_iter().filter(|k| k.model() == "875" && !payload::STANDIN) {
        recover_checks(k, &mut |name: &str, cond: bool, detail: String| check(&format!("{}: {name}", k.tag()), cond, detail));
    }
    safety_checks(&mut check);
    files_checks(&mut check);
    calclog_checks(&mut check);
    apps_checks(&mut check);
    notes_checks(&mut check);
    usb_checks(&mut check);
    time_checks(&mut check);
    cgplus_checks(&mut check);
    subject_checks(&mut check);
    selfupdate_checks(&mut check);
    cudb_checks(&mut check);
    myfiles_checks(&mut check);
    find_checks(&mut check);
    fromcalc_checks(&mut check);
    // --- Wine capture of the official app (step A), length + first 256 bytes of each write
    if let (Some(path), Some(mine)) = (capture, first_writes) {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let cap: Vec<(usize, Vec<u8>)> = text
                    .lines()
                    .filter_map(|l| {
                        let rest = l.strip_prefix("WriteData len=")?;
                        let (n, h) = rest.split_once(' ')?;
                        let h: String = h.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
                        let h = &h[..h.len() & !1];
                        let bytes = (0..h.len() / 2).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap()).collect();
                        Some((n.parse().ok()?, bytes))
                    })
                    .collect();
                let n = cap.len().saturating_sub(1); // its last write is the error terminate
                let same = (0..n).all(|i| mine[i].len() == cap[i].0 && mine[i].starts_with(&cap[i].1));
                check(&format!("matches Wine capture ({n} writes, length + first 256 B)"), n > 0 && same, String::new());
            }
            Err(_) => println!("no capture at {path}, skipped"),
        }
    }

    println!("SELFTEST {}", if ok { "PASSED" } else { "FAILED" });
    if ok { 0 } else { 1 }
}

/// How many 128 KiB blocks the OS's "erase all storage" routine at `at` erases. None if it isn't that routine: every
/// byte but the two instructions that make the count is compared, by hash.
fn erase_blocks(img: &[u8], at: usize) -> Option<u32> {
    const LEN: usize = 134;
    /// The routine's SHA-256 with those two instructions zeroed.
    const SHA: &str = "9943ffc8cd78c2c38ff2eead322c8734778debb7bbcbf0102c56795a1c7de3be";
    let mut code = img.get(at..at + LEN)?.to_vec();
    let mut take = |i: usize| u16::from_be_bytes([std::mem::take(&mut code[i]), std::mem::take(&mut code[i + 1])]);
    let (first, second) = (take(0x1A), take(0x26));
    if payload::sha256_hex(&code) != SHA {
        return None;
    }
    // mov #n,r10 puts a signed byte in r10; shll r10 doubles it.
    let mov = |w: u16| (w >> 8 == 0xEA && w & 0x80 == 0).then_some(u32::from(w & 0xFF));
    match (first, second) {
        (0x0009, w) => mov(w),
        (w, 0x4A00) => mov(w).map(|n| 2 * n),
        _ => None,
    }
}

/// How many blocks the storage config gives the storage: mov #n,r1, doubled by a shll r1 in the 15 MB image.
fn config_blocks(img: &[u8], cfg: usize) -> Option<u32> {
    let c = img.get(cfg..cfg + 10)?;
    (c[0] == 0xE1 && c[1] < 0x80).then(|| u32::from(c[1]) << u32::from(c[8..10] == [0x41, 0x00]))
}

/// The 875's 15 MB 02.20 that ran on a real one (29 Dec 2026, with the add-in menu of 2.0.4): SHA-256 from OS_START on.
const TESTED_875_220: &str = "301a68c9f3399d854c0f51bd30340c9134d2ae2f4e949c2a42aab805f482efaa";

/// The storage unlock's OS writes on mock calcs with the whole 32 MB of flash: what's asked, what's blanked,
/// in which order, and everything that has to stop before the first erase.
fn storage_checks(kit: Kit, check: &mut dyn FnMut(&str, bool, String)) {
    use crate::layout::{self, BIG_BYTES, Data, Found, Known, Layout, STOCK_BYTES};

    let id = if kit.is_875() { b"875\0\0U" } else { b"876\0\0\xAA" };
    const FLASH: usize = 0x200_0000;
    let user = (USER_ADDR - 0xA000_0000) as usize;
    let big_name = kit.storage_image().unwrap();
    let (jb, stock, big) = (payload::get(kit.image()).unwrap(), payload::get(kit.stock_image().unwrap()).unwrap(), payload::get(big_name).unwrap());

    // --- the image
    let (want, got) = os_checksum(&big);
    check(&format!("{big_name}: OS checksum {got:08X}"), want == got, String::new());
    let diff: Vec<usize> = (0..OS_END).filter(|&i| jb[i] != big[i]).collect();
    check("storage: image is our jailbreak + the storage patch", diff.len() == 71 + diff.iter().filter(|i| (0xB5FFF8..0xB5FFFC).contains(*i)).count(), format!("{} bytes", diff.len()));
    // The OS's own "erase all storage" (Initialize All) must cover the storage its config gives it: 61 blocks in
    // CASIO's layout, 142 in the 15 MB one. With 61 in the 15 MB image, 81 blocks keep old data and the storage
    // takes no files. The rest of the routine is CASIO's, so made-up images (tools/stub-payload.py) don't have it.
    for (what, img, want) in [("jailbreak", &jb, 61), ("CASIO's OS", &stock, 61), ("15 MB image", &big, 142)] {
        let (got, conf) = (erase_blocks(img, 0x1F_62C6), config_blocks(img, 0x3A_EF02));
        check(&format!("storage: {what}: Initialize All erases all {want} blocks"), (got == Some(want) || payload::STANDIN) && conf == Some(want), format!("erases {got:?}, config {conf:?}"));
    }
    check("storage: config bytes: jailbreak and CASIO stock, storage image expanded",
          layout::config_of(&jb) == Some(Layout::Stock) && layout::config_of(&stock) == Some(Layout::Stock)
              && layout::config_of(&big) == Some(Layout::Big), String::new());

    // --- the layout from the drive's size
    let sizes = [(STOCK_BYTES, Layout::Stock), (BIG_BYTES, Layout::Big), (13_123_584, Layout::Other), (14_131_200, Layout::Other), (8_800_000, Layout::Other), (4_766_208, Layout::Stock), (16_100_000, Layout::Other), (0, Layout::Other)];
    check("storage: drive size -> layout (4.7 and 15.0 MB, anything else is another patch)", sizes.iter().all(|&(n, l)| Layout::from_drive(n) == l), String::new());

    // --- a calc with an OS and files on it
    let calc = |os: &[u8], ver: &[u8], data: Option<Data>| {
        let mut f = vec![0xFFu8; FLASH];
        f[..OS_END].copy_from_slice(&os[..OS_END]);
        f[..OS_START].fill(0xFF);
        f[..BOOT_READ].fill(0x5A);
        f[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(id);
        match data {
            Some(Data::Stock) => f[user + 0x1234..user + 0x9_0000].fill(0x11),
            Some(Data::Big) => {
                f[user + 0x1234..user + 0x9_0000].fill(0x11);
                f[0x1F0_0000..0x1F1_0000].fill(0x22);
            }
            _ => {}
        }
        MockCalc::new(f, ver, &[1, 777])
    };
    let go = |m: &mut MockCalc, job: Job, ask: bool| {
        let mut msgs = vec![];
        job::flash(m, job, ask, &mut |x| msgs.push(x));
        msgs
    };
    let job = |action, storage, seen, saved| Job { action, storage, known: Known { seen, saved }, plus: false };
    let (jail, rest) = (Action::Jailbreak, Action::Restore);
    let v220 = &b"02.20.0202"[..];
    let os_is = |m: &MockCalc, img: &[u8]| {
        m.flash[OS_START..ID_IN_IMAGE] == img[OS_START..ID_IN_IMAGE] && m.flash[ID_IN_IMAGE + 6..OS_END] == img[ID_IN_IMAGE + 6..OS_END]
    };
    let user_is = |m: &MockCalc, before: &[u8]| m.flash[user..FLASH] == before[user..FLASH];
    let wiped = |m: &MockCalc| m.flash[user..FLASH].iter().all(|&b| b == 0xFF);
    const WIPE: (u32, usize) = (USER_ADDR, USER_LEN);
    const OS: (u32, usize) = (FLASH_ADDR, OS_END - OS_START);
    let wrs = |m: &MockCalc| m.writes.iter().filter(|w| matches!(parse(w), Ok((0x01, 0x57, _)))).count();
    let term = |m: &MockCalc| m.writes.iter().filter(|w| matches!(parse(w), Ok((0x18, _, _)))).count();

    // --- wipe + OS in one session, all three actions, both directions
    for (what, from, data, j, to) in [
        ("storage unlock on our jailbreak", &jb, Data::Stock, job(jail, true, Some(Layout::Stock), true), &big),
        ("storage unlock on CASIO's OS", &stock, Data::Stock, job(jail, true, None, true), &big),
        ("plain jailbreak on 15 MB", &big, Data::Big, job(jail, false, Some(Layout::Big), true), &jb),
        ("restore on 15 MB", &big, Data::Big, job(rest, false, Some(Layout::Big), true), &stock),
    ] {
        let mut m = calc(from, v220, Some(data));
        let msgs = go(&mut m, j, true);
        check(&format!("storage: {what}: done"), msgs.last() == Some(&Msg::Done(j.action, kit)), format!("{:?}", msgs.last()));
        check(&format!("storage: {what}: storage blanked, then the OS, one session"), m.regions == [WIPE, OS] && term(&m) == 1 && m.writes.last() == Some(&term_ok()), format!("{:X?}", m.regions));
        check(&format!("storage: {what}: flash: OS exact, storage all FF, bootcode kept"), os_is(&m, to) && wiped(&m) && m.flash[..BOOT_READ] == calc(from, v220, None).flash[..BOOT_READ], String::new());
        let at = |k: &Msg| msgs.iter().position(|x| x == k);
        check(&format!("storage: {what}: says wipe, then write"), matches!((at(&Msg::Ev(Event::WipeStarted)), at(&Msg::Ev(Event::WriteStarted))), (Some(a), Some(b)) if a < b), String::new());
        let pr: Vec<_> = msgs.iter().filter_map(|x| match x { Msg::Ev(Event::Progress(n, t)) => Some((*n, *t)), _ => None }).collect();
        check(&format!("storage: {what}: one progress bar over both"), pr.windows(2).all(|w| w[0].0 <= w[1].0 && w[0].1 == w[1].1) && pr.last() == Some(&(7872, 7872)), format!("{:?}", pr.last()));
        check(&format!("storage: {what}: helper lines round trip"), msgs.iter().all(|x| Msg::parse(&x.line()).as_ref() == Some(x)), String::new());
    }
    {
        // The very packets: 57 size+address, 4992 packets of FF, 58 with their sum, then the OS's own.
        let mut m = calc(&jb, v220, Some(Data::Stock));
        go(&mut m, job(jail, true, Some(Layout::Stock), true), true);
        let i = m.writes.iter().position(|w| matches!(parse(w), Ok((0x01, 0x57, _)))).unwrap();
        let cmd = |w: &[u8]| parse(w).unwrap().2.unwrap();
        let ff = vec![0xFF; CHUNK];
        let n = USER_LEN / CHUNK;
        let packs = (1..=n).all(|k| m.writes[i + k] == data_packet(0x57, n, k, &ff));
        let sum = format!("01380000A0C80000{:04X}", sum16(&vec![0xFF; USER_LEN]));
        check("storage: wipe packets: 57 01380000 A0C80000, 4992 x 4 KiB of FF, 58 + sum",
              cmd(&m.writes[i]) == b"01380000A0C80000" && packs && cmd(&m.writes[i + n + 1]).starts_with(sum.as_bytes()), sum);
        check("storage: next is the OS: 57 00B40000 A0020000", cmd(&m.writes[i + n + 2]) == b"00B40000A0020000", String::new());
    }

    // --- an earlier 13 MB test layout is not the 15 MB one: writing over it without blanking is what broke an 875
    if kit != Kit::M876 {
        // From OS_START on: what comes before it is an 876's, and never written.
        let got = payload::sha256_hex(&big[OS_START..]);
        check("storage: the 875 image is the one that was tested, with the erase fix", got == TESTED_875_220 || payload::STANDIN, got);
        // The 875's 02.20 is the 876's: nothing but the model marker and the checksum differs in the OS.
        let k6 = Kit::M876;
        for (what, a, b) in [("jailbreak", &jb, k6.image()), ("CASIO's OS", &stock, k6.stock_image().unwrap()), ("15 MB image", &big, k6.storage_image().unwrap())] {
            let b = payload::get(b).unwrap();
            let off: Vec<usize> = (OS_START..OS_END).filter(|&i| a[i] != b[i] && !(0xB5_FE80..0xB5_FE86).contains(&i) && !(0xB5_FFF8..0xB5_FFFC).contains(&i)).collect();
            check(&format!("storage: {what}: the 876's 02.20 but for the model marker"), off.is_empty(), format!("{} other bytes", off.len()));
        }
        let cg = payload::get("CGOS.g3a").unwrap();
        let part = &cg[cg.len() / 2..cg.len() / 2 + 256];
        check("storage: no CG100+ inside the 875 image, the flash after our loader hook is as in the jailbreak", !big.windows(256).any(|w| w == part) && big[0xB0_0400..0xB2_0000] == jb[0xB0_0400..0xB2_0000], String::new());
        let mut b13 = big.clone();
        b13[0x3A_EF02..0x3A_EF0C].copy_from_slice(&[0xE1, 0x3F, 0xE2, 0x68, 0x55, 0x43, 0x15, 0x72, 0x41, 0x00]);
        check("storage: 13 MB config read as another layout", layout::config_of(&b13).is_none(), String::new());
        for (what, a, st, to) in [("15 MB", jail, true, &big), ("4.7 MB", jail, false, &jb), ("CASIO's OS", rest, false, &stock)] {
            let mut m = calc(&b13, v220, Some(Data::Big));
            let before = m.flash.clone();
            let msgs = go(&mut m, job(a, st, None, false), true);
            check(&format!("storage: 13 MB -> {what}, files not saved: asks for them, nothing written"), matches!(msgs.last(), Some(Msg::Failed(Why::NeedFiles, _))) && m.flash == before && wrs(&m) == 0, format!("{:?}", msgs.last()));
            let mut m = calc(&b13, v220, Some(Data::Big));
            let msgs = go(&mut m, job(a, st, Some(Layout::Other), true), true);
            check(&format!("storage: 13 MB -> {what}: whole storage blanked, then the OS"), matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [WIPE, OS] && wiped(&m) && os_is(&m, to), format!("{:?}", msgs.last()));
        }
        for (what, from, j, to) in [("13 -> 15 MB", &b13, job(jail, true, Some(Layout::Other), true), &big), ("15 -> 4.7 MB", &big, job(jail, false, Some(Layout::Big), true), &jb), ("15 MB -> CASIO's OS", &big, job(rest, false, Some(Layout::Big), true), &stock)] {
            for at in [1, 1500, USER_LEN / CHUNK - 1] {
                let mut m = calc(from, v220, Some(Data::Big));
                (m.unplug_after, m.unplug_in) = (Some(at), USER_ADDR);
                let cut = go(&mut m, j, true);
                let kept = os_is(&m, from) && !m.regions.contains(&OS);
                let mut m = MockCalc::new(m.flash, v220, &[1]);
                let msgs = go(&mut m, j, true);
                check(&format!("storage: {what}, cut at packet {at} of the blanking: old OS whole; again: blanked, then the OS"), matches!(cut.last(), Some(Msg::Failed(Why::WipeCut, _))) && kept && m.regions == [WIPE, OS] && wiped(&m) && os_is(&m, to) && matches!(msgs.last(), Some(Msg::Done(..))), format!("{:?} {:?}", cut.last(), msgs.last()));
            }
            for at in [29, 1440, 2850] {
                let mut m = calc(from, v220, Some(Data::Big));
                m.unplug_after = Some(at);
                let cut = go(&mut m, j, true);
                let blank = wiped(&m);
                let mut m = MockCalc::new(m.flash, v220, &[1]);
                m.flasher_running = true;
                let again = Job { known: Known { seen: Some(j.want()), saved: true }, ..j };
                let msgs = go(&mut m, again, true);
                check(&format!("storage: {what}, cut at packet {at} of the OS: storage already blank; again: finished"), matches!(cut.last(), Some(Msg::Failed(Why::CutOff, _))) && blank && wiped(&m) && os_is(&m, to) && matches!(msgs.last(), Some(Msg::Done(..))), format!("{:?} {:?}", cut.last(), msgs.last()));
            }
        }
    }

    // --- nothing is blanked where the layout stays
    for (what, from, data, j, to) in [
        ("jailbreak on stock", &stock, Data::Stock, job(jail, false, None, false), &jb),
        ("restore on our jailbreak", &jb, Data::Stock, job(rest, false, None, false), &stock),
        ("storage unlock again", &big, Data::Big, job(jail, true, Some(Layout::Big), false), &big),
        ("jailbreak, files saved anyway", &jb, Data::Stock, job(jail, false, Some(Layout::Stock), true), &jb),
    ] {
        let mut m = calc(from, v220, Some(data));
        let before = m.flash.clone();
        let msgs = go(&mut m, j, true);
        check(&format!("storage: {what}: OS only, files untouched"), matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [OS] && user_is(&m, &before) && os_is(&m, to), format!("{:?}", msgs.last()));
    }

    // --- stops before the first erase
    let untouched = |m: &MockCalc, before: &[u8]| m.flash == before && wrs(m) == 0 && m.writes.last() == Some(&term_err());
    let other = {
        let mut o = big.clone();
        o[0x3A_EF03] = 127;
        o[0x3A_EF05] = 104;
        o
    };
    // Same byte sum as CASIO's config, other numbers: must not pass for stock.
    let twin = {
        let mut o = big.clone();
        o[0x3A_EF02..0x3A_EF0C].copy_from_slice(&[0xE1, 0x3C, 0xE2, 0x27, 0x55, 0x43, 0x15, 0x72, 0x55, 0x43]);
        o
    };
    let no_os = |data| {
        let mut m = calc(&jb, v220, data);
        m.flash[OS_START + 8..OS_START + 0x40_0000].fill(0x33);
        m.flash[OS_START..OS_START + 8].fill(0xFF);
        m.flasher_running = true; // what an app that died in the middle leaves
        m
    };
    let blind = |os: &[u8], ans: Vec<u8>| {
        let mut m = calc(os, v220, Some(Data::Stock));
        m.blind_58 = Some(ans);
        m
    };
    let mut cases: Vec<(&str, MockCalc, Job, bool, Why)> = vec![
        ("storage unlock, files not saved", calc(&jb, v220, Some(Data::Stock)), job(jail, true, Some(Layout::Stock), false), true, Why::NeedFiles),
        ("plain jailbreak on 15 MB, files not saved", calc(&big, v220, Some(Data::Big)), job(jail, false, None, false), true, Why::NeedFiles),
        ("restore on 15 MB, files not saved", calc(&big, v220, Some(Data::Big)), job(rest, false, None, false), true, Why::NeedFiles),
        ("restore on another storage patch, files not saved", calc(&other, v220, Some(Data::Big)), job(rest, false, None, false), true, Why::NeedFiles),
        ("a patch whose config adds up like CASIO's", calc(&twin, v220, Some(Data::Big)), job(jail, false, None, false), true, Why::NeedFiles),
        ("drive said 4.7 MB, the calc's OS says 15 MB (another calc)", calc(&big, v220, Some(Data::Big)), job(jail, true, Some(Layout::Stock), true), true, Why::Refused),
        ("flasher says yes to everything, no drive seen", blind(&big, ack()), job(jail, false, None, false), true, Why::NeedFiles),
        ("flasher says no to everything, no drive seen", blind(&big, nak04()), job(jail, false, None, false), true, Why::NeedFiles),
        ("flasher not asked, no drive seen", calc(&big, v220, Some(Data::Big)), job(rest, false, None, false), false, Why::NeedFiles),
        ("no OS, files in the 15 MB layout, plain jailbreak", no_os(Some(Data::Big)), job(jail, false, None, false), true, Why::Refused),
    ];
    let stock_cut = no_os(Some(Data::Stock));
    // The 876 asks for Legacy storage to be ticked; an 875 may never have been meant to get 15 MB, so it gets what fits its files.
    if kit == Kit::M876 {
        cases.push(("no OS, files in the stock layout, storage unlock", stock_cut, job(jail, true, None, false), true, Why::Refused));
    } else {
        let mut m = stock_cut;
        let before = m.flash.clone();
        let msgs = go(&mut m, job(jail, true, None, false), true);
        check("storage: no OS, files in the stock layout, storage unlock: the 4.7 MB OS, files untouched", msgs.last() == Some(&Msg::Done(jail, kit)) && m.regions == [OS] && user_is(&m, &before) && os_is(&m, &jb), format!("{:?}", msgs.last()));
    }
    for (what, mut m, j, ask, want) in cases {
        let before = m.flash.clone();
        let msgs = go(&mut m, j, ask);
        check(&format!("storage: stops, nothing erased: {what}"), matches!(msgs.last(), Some(Msg::Failed(w, _)) if *w == want) && untouched(&m, &before), format!("{:?}", msgs.last()));
    }
    // --- 1.0.0: the 15 MB storage is Jailbreak's default. (What can't take it: storage_fallback_checks.)
    {
        let mut m = calc(&jb, v220, Some(Data::Stock));
        let msgs = go(&mut m, job(jail, true, None, false), true);
        check("storage default on a calc with files: asks for them first, nothing written", matches!(msgs.last(), Some(Msg::Failed(Why::NeedFiles, _))) && wrs(&m) == 0, format!("{:?}", msgs.last()));
        check("storage default: Legacy storage gives the plain job", job(jail, false, None, false).want() == Layout::Stock && job(jail, true, None, false).want() == Layout::Big, String::new());
    }

    // --- the fallback tries go by the drive's size
    {
        let mut m = blind(&jb, nak04());
        let before = m.flash.clone();
        let msgs = go(&mut m, job(jail, false, Some(Layout::Stock), false), true);
        check("storage: flasher can't say, drive was 4.7 MB: plain jailbreak goes on, files stay", matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [OS] && user_is(&m, &before), format!("{:?}", msgs.last()));
        let mut m = calc(&jb, v220, Some(Data::Stock));
        let msgs = go(&mut m, job(jail, true, Some(Layout::Stock), true), false);
        check("storage: not asked, drive was 4.7 MB, files saved: wipe + OS", matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [WIPE, OS], format!("{:?}", msgs.last()));
    }

    // --- cut off in either part, then pressed again
    {
        let j = job(jail, true, Some(Layout::Stock), true);
        let mut m = calc(&jb, v220, Some(Data::Stock));
        (m.unplug_after, m.unplug_in) = (Some(1500), USER_ADDR);
        let msgs = go(&mut m, j, true);
        check("storage: cable pulled while blanking: old OS still there", matches!(msgs.last(), Some(Msg::Failed(Why::WipeCut, s)) if s.starts_with("19%")) && os_is(&m, &jb) && &m.flash[OS_START..OS_START + 8] == b"CASIOWIN", format!("{:?}", msgs.last()));
        let mut m = MockCalc::new(m.flash, v220, &[1]);
        let msgs = go(&mut m, j, true);
        check("storage: ... pressed again: wipe + OS", matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [WIPE, OS] && os_is(&m, &big), format!("{:?}", msgs.last()));

        let mut m = calc(&jb, v220, Some(Data::Stock));
        m.unplug_after = Some(1065);
        let msgs = go(&mut m, j, true);
        check("storage: cable pulled in the OS: cut off, no OS header", matches!(msgs.last(), Some(Msg::Failed(Why::CutOff, _))) && wiped(&m) && m.flash[OS_START..OS_START + 8] == [0xFF; 8], format!("{:?}", msgs.last()));
        let mut m = MockCalc::new(m.flash, v220, &[1]);
        m.flasher_running = true;
        // As the window sends it after a cut off write.
        let msgs = go(&mut m, job(jail, true, Some(Layout::Big), true), true);
        check("storage: ... pressed again (flasher still running): the OS, storage already blank", matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [OS] && os_is(&m, &big) && wiped(&m), format!("{:?}", msgs.last()));

        // A plain write that was cut off: its files are still there, and the same write keeps them.
        for (what, data, j, img) in [("plain jailbreak", Data::Stock, job(jail, false, None, false), &jb), ("storage unlock", Data::Big, job(jail, true, None, false), &big)] {
            let mut m = no_os(Some(data));
            let before = m.flash.clone();
            let msgs = go(&mut m, j, true);
            check(&format!("storage: no OS, files in its layout: {what} brings them back"), matches!(msgs.last(), Some(Msg::Done(..))) && m.regions == [OS] && user_is(&m, &before) && os_is(&m, img), format!("{:?}", msgs.last()));
        }
    }

    // --- decide: nothing is ever blanked without a full backup
    {
        let founds = [Found::Runs(Layout::Stock), Found::Runs(Layout::Big), Found::Runs(Layout::Other), Found::NoOs(Data::Blank), Found::NoOs(Data::Stock), Found::NoOs(Data::Big), Found::Unknown];
        let seens = [None, Some(Layout::Stock), Some(Layout::Big), Some(Layout::Other)];
        let mut bad = vec![];
        for f in founds {
            for seen in seens {
                for saved in [false, true] {
                    for want in [Layout::Stock, Layout::Big] {
                        let r = layout::decide(f, Known { seen, saved }, want);
                        let wipe_unsaved = r == Ok(true) && !saved;
                        let kept_wrong = r == Ok(false) && matches!(f, Found::Runs(l) if l != want);
                        let blind_guess = r == Ok(false) && f == Found::Unknown && seen != Some(want);
                        if wipe_unsaved || kept_wrong || blind_guess {
                            bad.push(format!("{f:?} {seen:?} {saved} {want:?}"));
                        }
                    }
                }
            }
        }
        check("storage: 112 cases: never blanks unsaved files, never keeps another layout", bad.is_empty(), format!("{bad:?}"));
    }

    // --- the helper's argument, and the rescue
    let mut jobs = vec![];
    for (a, st) in [(jail, false), (jail, true), (rest, false)] {
        for seen in [None, Some(Layout::Stock), Some(Layout::Big), Some(Layout::Other)] {
            jobs.extend([job(a, st, seen, false), job(a, st, seen, true)]);
        }
    }
    check("storage: helper argument round trip, anything else refused", jobs.iter().all(|j| Job::from_arg(&j.arg()) == Some(*j)) && ["", "jailbreak+", "restore+storage", "jailbreak,seen=15", "jailbreak,save", "jailbreak,saved,"].iter().all(|s| Job::from_arg(s).is_none()), String::new());
    check("storage: rescue payload zeroes 8C04A59C and 8C04A5A0", {
        // The second packet's code: r1 = AC04A59C, zero at (r1) and (4,r1), then a branch to itself.
        let b = unstick_blob();
        let code = parse(&b[34..]).ok().and_then(|p| p.2).and_then(|d| unescape(&d[8..]).ok()).unwrap_or_default();
        code == [0xD1, 0x02, 0xE0, 0x00, 0x21, 0x02, 0x11, 0x01, 0xAF, 0xFE, 0x00, 0x09, 0xAC, 0x04, 0xA5, 0x9C]
    }, format!("{} B", unstick_blob().len()));
}

/// Erase and restore (src/recover.rs) on a mock 875 with all 32 MB of flash: the order and the ranges of the
/// writes, every check on its own, and what a pulled cable leaves behind.
fn recover_checks(kit: Kit, check: &mut dyn FnMut(&str, bool, String)) {
    const FLASH: usize = 0x200_0000;
    let user = (USER_ADDR - 0xA000_0000) as usize;
    let stock = crate::recover::whole(kit).unwrap();
    check("recover: CASIO's start-up code for an 875 is the one on a real 875", payload::sha256_hex(&stock[..BOOT_READ]) == crate::recover::SHA_BOOT_875, payload::sha256_hex(&stock[..BOOT_READ]));
    // After a cut in the OS, or with the flasher left running, no version is known: then 02.20 goes back.
    let again_kit = crate::recover::kit(None);
    let stock0 = payload::get(again_kit.stock_image().unwrap()).unwrap();
    // CASIO's start-up code, a piece that differs per calculator, a jailbroken OS, and files in the wrong layout.
    let mut base = vec![0xFFu8; FLASH];
    base[..OS_START].copy_from_slice(&stock[..OS_START]);
    for (i, b) in base[0x1F000..OS_START].iter_mut().enumerate() {
        *b = (i as u8) ^ 0x5A;
    }
    base[OS_START..OS_END].copy_from_slice(&payload::get(kit.image()).unwrap()[OS_START..]);
    base[OS_END + 0x1000..OS_END + 0x2000].fill(0x33);
    for a in (user..FLASH).step_by(0x20000) {
        base[a..a + 0x1234].fill(0x11);
    }
    let base = base;
    let ver: &[u8] = if kit == Kit::M875 { b"02.00.2202" } else { b"02.20.0202" };
    let run = |m: &mut MockCalc| {
        let mut msgs = vec![];
        job::flash(m, Job::plain(Action::Recover875), true, &mut |x| msgs.push(x));
        msgs
    };
    // Every write command (01 57) sent: its address.
    let erases = |m: &MockCalc| -> Vec<u32> {
        m.writes
            .iter()
            .filter_map(|w| parse(w).ok())
            .filter(|(t, st, _)| (*t, *st) == (0x01, 0x57))
            .map(|(_, _, d)| u32::from_str_radix(std::str::from_utf8(&d.unwrap()[8..16]).unwrap(), 16).unwrap())
            .collect()
    };
    let done = Msg::Done(Action::Recover875, kit);
    let done0 = Msg::Done(Action::Recover875, again_kit);
    // The whole flash as it has to end up. Its ID is the image's: the start-up code check covers it.
    let mut want = base.clone();
    want[OS_START..OS_END].copy_from_slice(&stock[OS_START..]);
    want[ID_IN_IMAGE..ID_IN_IMAGE + 6].copy_from_slice(&base[ID_IN_BOOT..ID_IN_BOOT + 6]);
    want[user..].fill(0xFF);
    let mut want0 = want.clone();
    want0[OS_START..ID_IN_IMAGE].copy_from_slice(&stock0[OS_START..ID_IN_IMAGE]);
    want0[ID_IN_IMAGE + 6..OS_END].copy_from_slice(&stock0[ID_IN_IMAGE + 6..OS_END]);

    let mut m = MockCalc::new(base.clone(), ver, &[1, 2000]);
    let msgs = run(&mut m);
    check("recover: 875 -> done", msgs.last() == Some(&done), format!("{:?}", msgs.last()));
    check("recover: storage blanked and verified first, then the OS, nothing else", m.regions == [(USER_ADDR, USER_LEN), (FLASH_ADDR, OS_END - OS_START)] && erases(&m) == [USER_ADDR, FLASH_ADDR], String::new());
    check("recover: whole 32 MB as expected, below 0x20000 and 0xB60000-0xC80000 untouched", m.flash == want, String::new());
    // To compare with the packets of the tool that did it on a real 875.
    println!("PACKETS recover-{} {} {}", kit.tag(), m.writes.len(), hexsum(&framed(&m.writes)));
    check("recover: helper lines round trip", msgs.iter().all(|x| Msg::parse(&x.line()).as_ref() == Some(x)), String::new());
    check("recover: job round trips", Job::from_arg(&Job::plain(Action::Recover875).arg()) == Some(Job::plain(Action::Recover875)), String::new());

    // --- each check alone stops it before the first erase
    let mut refused = |name: &str, mut m: MockCalc| {
        let msgs = run(&mut m);
        let ok = matches!(msgs.last(), Some(Msg::Failed(Why::Refused, s)) if s.contains("Nothing was written"));
        check(&format!("recover: {name}: refused, nothing erased"), ok && erases(&m).is_empty() && m.writes.last() == Some(&term_err()), format!("{:?}", msgs.last()));
    };
    let with = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut f = base.clone();
        edit(&mut f);
        MockCalc::new(f, ver, &[])
    };
    refused("model 876", with(&|f| f[ID_IN_BOOT..ID_IN_BOOT + 3].copy_from_slice(b"876")));
    refused("one start-up byte differs", with(&|f| f[0x5000] ^= 0xFF));
    refused("16 MB chip", with(&|f| f.copy_within(..FLASH / 2, FLASH / 2)));
    refused("02.10", MockCalc::new(base.clone(), b"02.10.0202", &[]));
    for (name, answer) in [("memory answers always yes", ack()), ("memory answers always no", nak04())] {
        let mut m = with(&|_| {});
        m.blind_58 = Some(answer);
        refused(name, m);
    }
    {
        let mut img = stock.clone();
        img[0x30_0000] ^= 1;
        let mut m = with(&|_| {});
        let r = crate::recover::prepare_with(img, &mut m, std::str::from_utf8(ver).ok(), &base[..BOOT_READ], &mut |_| {});
        check("recover: another OS image: refused before anything is sent", matches!(r, Err(Fail::Refused(_))) && m.writes.is_empty(), String::new());
    }
    {
        let mut m = with(&|_| {});
        m.os_error = true;
        let msgs = run(&mut m);
        check("recover: OS ERROR screen: stops, nothing erased", matches!(msgs.last(), Some(Msg::Failed(Why::OsError, _))) && erases(&m).is_empty(), String::new());
    }

    // --- the cable pulled, then another try with the flasher still running, as the app offers it
    for (part, addr, n, why) in [
        ("storage", USER_ADDR, 1, Why::WipeCut),
        ("storage", USER_ADDR, 4940, Why::WipeCut),
        ("OS", FLASH_ADDR, 1, Why::CutOff),
        ("OS", FLASH_ADDR, 1440, Why::CutOff),
        ("OS", FLASH_ADDR, 2879, Why::CutOff),
    ] {
        let mut m = with(&|_| {});
        (m.unplug_after, m.unplug_in) = (Some(n), addr);
        let msgs = run(&mut m);
        let cut = matches!(msgs.last(), Some(Msg::Failed(w, _)) if *w == why);
        // Cut off in the storage: the OS is still there. In the OS: it can't start half written.
        let state = if addr == USER_ADDR { erases(&m) == [USER_ADDR] && m.flash[..user] == base[..user] } else { m.flash[OS_START..OS_START + 8] == [0xFF; 8] };
        check(&format!("recover: pulled at {part} packet {n}: {why:?}"), cut && state && m.flash[..OS_START] == base[..OS_START], format!("{:?}", msgs.last()));
        let mut again = MockCalc::new(m.flash, ver, &[]);
        again.flasher_running = true;
        let msgs = run(&mut again);
        check(&format!("recover: pulled at {part} packet {n}: the next try finishes, no upload"), msgs.last() == Some(&done0) && again.upload.is_empty() && again.flash == want0, format!("{:?}", msgs.last()));
    }
}

/// What keeps a write from leaving a calculator without an OS, and gets an OS back on one that has none.
fn safety_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::hold;
    use crate::job::Held;
    use crate::layout::{self, Layout};
    use crate::proto::{Fail, reopen, usb_retry};
    use std::time::{Duration, Instant};

    // --- a model 875 that reports no version
    let (os875, user) = (payload::get(Kit::M875.image()).unwrap(), (USER_ADDR - 0xA000_0000) as usize);
    let calc = |ver_in_flash: &[u8; 10]| {
        let mut f = vec![0xFFu8; 0x200_0000];
        f[..OS_END].copy_from_slice(&os875[..OS_END]);
        f[..OS_START].fill(0xFF);
        f[..BOOT_READ].fill(0x5A);
        f[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(b"875\0\0U");
        f[VER_IN_IMAGE..VER_IN_IMAGE + 10].copy_from_slice(ver_in_flash);
        f[user + 0x1234..user + 0x9_0000].fill(0x11);
        let mut m = MockCalc::new(f, b"02.00.0202", &[1, 777]);
        m.flasher_running = true; // device info is skipped: no version
        m
    };
    // The same calculator with CASIO's 02.20, where its storage setting is somewhere else.
    let calc_220 = |running: bool| {
        let mut f = calc(b"02.20.0000").flash;
        f[OS_START..OS_END].copy_from_slice(&payload::get(Kit::M875Os220.stock_image().unwrap()).unwrap()[OS_START..OS_END]);
        let mut m = MockCalc::new(f, b"02.20.2202", &[1, 777]);
        m.flasher_running = running;
        m
    };
    let go = |m: &mut MockCalc, a: Action, storage: bool| {
        let mut msgs = vec![];
        job::flash(m, Job { storage, ..Job::plain(a) }, true, &mut |x| msgs.push(x));
        msgs
    };
    const OS: (u32, usize) = (FLASH_ADDR, OS_END - OS_START);
    // With no OS left, an 875 gets 02.20 (pick_silent_875).
    let no_os_kit = Kit::M875Os220;
    for (a, img) in [(Action::Jailbreak, no_os_kit.image()), (Action::Restore, no_os_kit.stock_image().unwrap())] {
        let img = payload::get(img).unwrap();
        // The write is cut off, the flasher still runs, and the same button is pressed again.
        let mut m = calc(b"02.00.0000");
        m.flasher_running = false;
        m.unplug_after = Some(1065);
        let first = go(&mut m, a, true);
        let mut m = MockCalc::new(m.flash, b"02.00.0202", &[1]);
        m.flasher_running = true;
        let again = go(&mut m, a, a == Action::Jailbreak); // 15 MB is what the app asks for unless told otherwise
        check(&format!("875: {} cut off, pressed again: gets its OS, files kept", a.tag()),
              matches!(first.last(), Some(Msg::Failed(Why::CutOff, _))) && again.last() == Some(&Msg::Done(a, no_os_kit)) && m.regions == [OS]
                  && m.flash[OS_START..ID_IN_IMAGE] == img[OS_START..ID_IN_IMAGE] && m.flash[user + 0x1234] == 0x11,
              format!("{:?} {:?}", first.last(), again.last()));
    }
    let mut m = calc(b"02.00.0000");
    let msgs = go(&mut m, Action::Jailbreak, true);
    check("875: a first try left the flasher running, 02.00.0000 in flash: goes on", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875)), format!("{:?}", msgs.last()));
    let msgs = go(&mut calc_220(true), Action::Jailbreak, false);
    check("875: the same with 02.20.0000 in flash: goes on, with 02.20", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875Os220)), format!("{:?}", msgs.last()));
    for v in [b"02.10.0000", b"02.00.0010", b"02.92.0000"] {
        let mut m = calc(v);
        let msgs = go(&mut m, Action::Jailbreak, true);
        check(&format!("875: no version, {} in flash: refused, nothing written", String::from_utf8_lossy(v)), matches!(msgs.last(), Some(Msg::Failed(Why::Refused, _))) && !m.has_wr(), String::new());
    }
    let mut m = calc(b"02.00.0000");
    m.blind_58 = Some(ack());
    let msgs = go(&mut m, Action::Jailbreak, true);
    check("875: no version and a flasher that can't say: refused, nothing written", matches!(msgs.last(), Some(Msg::Failed(Why::Refused, _))) && !m.has_wr(), String::new());

    // --- Get CG100+ on an 875 (experimental since 26 Dec): the OS with the storage as it is, on 02.00 and on 02.20
    let plus = |m: &mut MockCalc, storage: bool| {
        let mut msgs = vec![];
        job::flash(m, Job { storage, plus: true, ..Job::plain(Action::Jailbreak) }, true, &mut |x| msgs.push(x));
        msgs.pop()
    };
    let mut m = calc(b"02.00.0000");
    m.flasher_running = false;
    let r = plus(&mut m, true);
    check("875: Get CG100+: its OS, the storage stays", r == Some(Msg::Done(Action::Jailbreak, Kit::M875)) && m.regions == [OS], format!("{r:?} {:?}", m.regions));
    let mut m = calc_220(false);
    let r = plus(&mut m, true);
    check("875 on 02.20: Get CG100+: asks for the files first, for the 15 MB storage", matches!(r, Some(Msg::Failed(Why::NeedFiles, _))) && !m.has_wr(), format!("{r:?}"));
    // CASIO's 02.10: 02.20 with the storage as it is first, as an 876. The next time it is on 02.20.
    let mut m = MockCalc::new(calc(b"02.10.0000").flash, b"02.10.0202", &[1, 777]);
    let r = plus(&mut m, true);
    check("875 on 02.10: Get CG100+: 02.20, the storage stays 4.7 MB", r == Some(Msg::Done(Action::Jailbreak, Kit::M875Os220)) && m.regions == [OS], format!("{r:?} {:?}", m.regions));
    let mut m = calc_220(false);
    let r = plus(&mut m, false);
    check("875 on 02.20: Get CG100+, Legacy storage: 02.20, the storage stays 4.7 MB", r == Some(Msg::Done(Action::Jailbreak, Kit::M875Os220)) && m.regions == [OS], format!("{r:?} {:?}", m.regions));
    let mut m = calc(b"02.00.0000");
    m.flash[OS_START..OS_START + 0x40_0000].fill(0xFF);
    let r = plus(&mut m, true);
    check("875: Get CG100+ with no OS on it: gets its OS all the same", r == Some(Msg::Done(Action::Jailbreak, no_os_kit)), format!("{r:?}"));
    let j = Job { storage: true, plus: true, ..Job::plain(Action::Jailbreak) };
    check("storage: helper argument carries \"for CG100+\"", j.arg() == "jailbreak+storage,plus" && Job::from_arg(&j.arg()) == Some(j), j.arg());

    // --- an 875 whose storage another build made 15 MB
    check("875: our images have CASIO's storage config", [Kit::M875, Kit::M875Os220].iter().flat_map(|k| [k.image(), k.stock_image().unwrap()]).collect::<Vec<_>>().iter().all(|n| layout::config_of(&payload::get(n).unwrap()) == Some(Layout::Stock)), String::new());
    for running in [false, true] {
        let mut m = calc(b"02.00.0000");
        m.flash[0x34_9EAA..0x34_9EB4].copy_from_slice(&[0xE1, 0x47, 0xE2, 0x77, 0x55, 0x43, 0x15, 0x72, 0x41, 0x00]);
        m.flasher_running = running;
        let before = m.flash.clone();
        let msgs = go(&mut m, Action::Jailbreak, false);
        check(&format!("875: 15 MB storage from another build: refused, nothing written (flasher running: {running})"), matches!(msgs.last(), Some(Msg::Failed(Why::Refused, s)) if s.contains("bigger storage")) && m.flash == before, format!("{:?}", msgs.last()));
    }
    let mut m = calc(b"02.00.0000");
    m.flash[OS_START..OS_START + 0x40_0000].fill(0xFF);
    m.flash[0x1F0_0000..0x1F1_0000].fill(0x22);
    let before = m.flash.clone();
    let msgs = go(&mut m, Action::Jailbreak, false);
    check("875: ... with no OS, Legacy ticked: refused, says to untick it, nothing written", matches!(msgs.last(), Some(Msg::Failed(Why::Refused, s)) if s.contains("Untick Legacy storage")) && m.flash == before, format!("{:?}", msgs.last()));
    let mut m = MockCalc::new(before.clone(), b"02.00.0202", &[1]);
    m.flasher_running = true;
    let msgs = go(&mut m, Action::Jailbreak, true);
    check("875: ... with no OS: gets the 15 MB OS, its files kept", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875Os220)) && m.regions == [OS] && m.flash[user..] == before[user..], format!("{:?}", msgs.last()));

    // --- the goodbye after a checked write
    let mut m = calc(b"02.00.0000");
    m.gone_at_end = true;
    let msgs = go(&mut m, Action::Jailbreak, false);
    check("cable out after the calc checked the OS: done, not \"no OS\"", msgs.last() == Some(&Msg::Done(Action::Jailbreak, Kit::M875)), format!("{:?}", msgs.last()));

    // --- one bad USB transfer or open doesn't end a write
    let tries = |fails: u32, f: Fail| {
        let mut n = 0;
        let r = usb_retry("test", Duration::ZERO, &mut || {
            n += 1;
            if n <= fails { Err(f.clone()) } else { Ok(()) }
        });
        (r.is_ok(), n)
    };
    let gone = || Fail::Gone("test".into());
    check("usb: 3 broken transfers in a row are retried, the 4th ends it, a calc's no isn't retried",
          tries(0, gone()) == (true, 1) && tries(3, gone()) == (true, 4) && tries(9, gone()) == (false, 4) && tries(9, Fail::Proto("no".into())) == (false, 1), String::new());
    let mut n = 0;
    let r = reopen(Duration::from_secs(5), Duration::from_millis(1), &mut || {
        n += 1;
        if n < 5 { Err(gone()) } else { Ok(n) }
    });
    let late = reopen::<()>(Duration::from_millis(20), Duration::from_millis(5), &mut || Err(gone()));
    check("usb: reopening after the erase goes on until the calc opens, then gives up in time", r == Ok(5) && late.is_err(), String::new());

    // --- a try that breaks off before the write is made again by itself (Windows errors 55 and 121 in the install logs), on
    // one calculator that stays the same over all tries, with what it had left to say
    {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;
        /// Its transfer number "breaks" fails: the USB side of it, not the calc.
        struct Cable {
            calc: Rc<RefCell<MockCalc>>,
            n: Rc<Cell<usize>>,
            breaks: usize,
        }
        impl Cable {
            fn ok(&self) -> R<()> {
                self.n.set(self.n.get() + 1);
                if self.n.get() == self.breaks { Err(Fail::Gone("SCSI C2: Windows error 121".into())) } else { Ok(()) }
            }
        }
        impl Transport for Cable {
            fn write(&mut self, d: &[u8]) -> R<()> {
                self.ok()?;
                self.calc.borrow_mut().write(d)
            }
            fn read(&mut self, n: usize, t: Duration) -> R<Vec<u8>> {
                self.ok()?;
                self.calc.borrow_mut().read(n, t)
            }
            fn reconnect(&mut self) -> R<()> {
                self.calc.borrow_mut().reconnect()
            }
            fn drain(&mut self) -> R<usize> {
                self.calc.borrow_mut().drain()
            }
        }
        // (opens that fail with 55 first, the transfer that breaks with 121, bytes nobody had fetched)
        let run = |closed: u32, breaks: usize, left: &[u8]| {
            let mut m = calc(b"02.00.0000");
            m.flasher_running = false;
            m.left_over(left);
            let (m, n) = (Rc::new(RefCell::new(m)), Rc::new(Cell::new(0)));
            let (mut opens, mut msgs) = (0, vec![]);
            let mut open = || {
                opens += 1;
                if opens <= closed {
                    return Err(Fail::Gone("can't open the calculator (Windows error 55; run as administrator)".into()));
                }
                // A calc that was asked to come back does so without us too: with the flasher running, its first ACK said.
                let mut c = m.borrow_mut();
                if c.reconnect().is_ok() {
                    c.flasher_running = true;
                }
                drop(c);
                Ok(Cable { calc: m.clone(), n: n.clone(), breaks })
            };
            crate::device::tries(Job::plain(Action::Jailbreak), &mut open, &mut || true, &mut |x| msgs.push(x));
            let whole = m.borrow().regions == [OS];
            (opens, whole, msgs.pop())
        };
        let done = Some(Msg::Done(Action::Jailbreak, Kit::M875));
        let r = run(2, 0, b"");
        check("tries: error 55 at opening, twice: the third try writes", r == (3, true, done.clone()), format!("{r:?}"));
        let r = run(9, 0, b"");
        check("tries: error 55 every time: four tries, then it says so", r.0 == 4 && !r.1 && matches!(&r.2, Some(Msg::Failed(Why::Before, s)) if s.contains("error 55")), format!("{r:?}"));
        // At the start, in the upload, in the read-back: whatever the calc had answered is still there for the next try.
        for at in [2, 3, 4, 7, 12] {
            let r = run(0, at, b"");
            check(&format!("tries: error 121 at transfer {at}: the next try writes"), r == (2, true, done.clone()), format!("{r:?}"));
        }
        for left in [&ack()[..], &nak04(), &simple(0x06, 0x07), b"\x02501", &[0u8; 300]] {
            let r = run(0, 0, left);
            // (NAK 04 is what the OS ERROR screen says. An ACK can't be told from the right answer: every answer is one behind, up to
            // "last flasher packet: calc answered 0600070", and the next try starts clean.)
            let fine = if left == nak04() { !r.1 && matches!(r.2, Some(Msg::Failed(Why::OsError, _))) } else { r.1 && r.2 == done };
            check(&format!("tries: {:?} left over from an earlier session: {}", show(&left[..left.len().min(6)]), if left == nak04() { "taken for OS ERROR, nothing written" } else { "dropped, the write goes on" }), fine, format!("{r:?}"));
        }
    }

    // --- ejecting a drive that has gone by itself is no error
    let gone_drive = crate::storage::Drive { dev: if cfg!(windows) { "?:".into() } else { "/dev/casio-unlocked-gone".into() }, disk: "/dev/casio-unlocked-gone".into(), size: 0 };
    let r = crate::storage::eject(&gone_drive).map_err(|e| e.to_string());
    check("eject: the cable was pulled after the copy: nothing to eject, no error", r.is_ok(), format!("{r:?}"));

    // --- one job at a time
    if let Some(a) = hold::one() {
        let second = hold::one().is_some();
        drop(a);
        check("hold: a second copy can't start a job until the first is done", !second && hold::one().is_some(), String::new());
    } else {
        check("hold: a second copy can't start a job until the first is done", false, "a Casio Unlocked job is running on this computer".into());
    }
    check("hold: \"busy\" goes through the helper's lines", Msg::parse(&Msg::Failed(Why::Busy, "x".into()).line()) == Some(Msg::Failed(Why::Busy, "x".into())), String::new());

    // --- a crash elsewhere in the app waits for the write; Ctrl-C and friends don't end it
    let mut got = vec![];
    let mut sink = |m: Msg| got.push(m);
    let mut held = Held::new(&mut sink);
    held.send(Msg::Ev(Event::Status("before".into())));
    let t = Instant::now();
    std::thread::spawn(hold::wait_for_write).join().unwrap();
    let free = t.elapsed() < Duration::from_millis(500);
    held.send(Msg::Ev(Event::WriteStarted));
    #[cfg(unix)]
    for s in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM, libc::SIGTSTP] {
        unsafe { libc::raise(s) };
    }
    hold::wait_for_write(); // the writing thread itself must not wait for itself
    // (counted from when that thread runs: on a busy computer it can start late)
    let (up, started) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let t = Instant::now();
        let _ = up.send(());
        hold::wait_for_write();
        t.elapsed()
    });
    let _ = started.recv();
    std::thread::sleep(Duration::from_millis(400));
    let waiting = !other.is_finished();
    drop(held);
    let waited = other.join().unwrap();
    check("hold: a crash waits for the write to end, signals don't stop it", free && waiting && waited >= Duration::from_millis(250) && got.len() == 2, format!("{waited:?}"));
}

/// 1.0.0: the 15 MB storage is Jailbreak's default. A calculator that can't take it gets the normal jailbreak: no
/// error, its files untouched, and it says so in the log.
fn storage_fallback_checks(check: &mut dyn FnMut(&str, bool, String)) {
    let user = (USER_ADDR - 0xA000_0000) as usize;
    check("storage: only 02.20 has the image, on both models", Kit::ALL.iter().all(|k| k.storage_image().is_some() == (*k != Kit::M875)), String::new());
    let cases = [("876 on 02.00", b"876\0\0\xAA", b"02.00.0212", Kit::M876, "off 02.20"), ("875", b"875\0\0U", b"02.00.0202", Kit::M875, "875")];
    for (what, id, ver, kit, why) in cases {
        let img = payload::get(kit.image()).unwrap();
        let mut f = vec![0xFFu8; 0x200_0000];
        f[..OS_END].copy_from_slice(&payload::get(Kit::M876.image()).unwrap()[..OS_END]);
        f[..OS_START].fill(0xFF);
        f[..BOOT_READ].fill(0x5A);
        f[ID_IN_BOOT..ID_IN_BOOT + 6].copy_from_slice(id);
        f[VER_IN_IMAGE..][..10].copy_from_slice(ver);
        f[user + 0x1234..user + 0x9_0000].fill(0x11);
        let before = f.clone();
        let mut m = MockCalc::new(f, ver, &[1, 777]);
        let mut msgs = vec![];
        job::flash(&mut m, Job { storage: true, ..Job::plain(Action::Jailbreak) }, true, &mut |x| msgs.push(x));
        let said = msgs.iter().any(|x| matches!(x, Msg::Ev(Event::Status(s)) if s.starts_with("15 MB storage: not for") && s.contains(why)));
        let os_is = m.flash[OS_START..ID_IN_IMAGE] == img[OS_START..ID_IN_IMAGE] && m.flash[ID_IN_IMAGE + 6..OS_END] == img[ID_IN_IMAGE + 6..OS_END];
        check(&format!("storage default on an {what}: the normal jailbreak, OS only, files untouched"),
              msgs.last() == Some(&Msg::Done(Action::Jailbreak, kit)) && m.regions == [(FLASH_ADDR, OS_END - OS_START)] && m.flash[user..] == before[user..] && os_is && said, format!("{:?}", msgs.last()));
        let msgs: Vec<String> = msgs.iter().map(|x| x.line()).collect();
        check(&format!("storage default on an {what}: helper lines round trip"), msgs.iter().all(|l| Msg::parse(l).is_some_and(|x| x.line() == *l)), String::new());
    }
}

/// Copying the calculator's files off and back, on plain folders standing in for its drive.
fn files_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::files::{self, Fail};
    use std::fs;
    use std::path::Path;

    let base = std::env::temp_dir().join(format!("cu-selftest-files-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (drive, pc) = (base.join("drive"), base.join("pc"));
    let mk = |root: &Path, name: &str, d: &[u8]| {
        let p = root.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, d).unwrap();
    };
    let rnd = |n: usize, mut s: u32| -> Vec<u8> { (0..n).map(|_| { s = s.wrapping_mul(1103515245).wrapping_add(12345); (s >> 16) as u8 }).collect() };
    let all: Vec<(&str, Vec<u8>)> = vec![("CGOS.g3a", rnd(100_001, 1)), ("A empty.txt", vec![]), ("PICT/Pic one.g3p", rnd(4096, 2)), ("PICT/deep/x.bin", rnd(8193, 3)), ("mpm.bin", rnd(8512, 4)), ("z\u{e9}t\u{e9}.txt", b"hello".to_vec())];
    for (n, d) in &all {
        mk(&drive, n, d);
    }
    fs::create_dir_all(drive.join("EMPTY")).unwrap();
    mk(&drive, "@MainMem/MAIN/x", b"main memory");
    mk(&drive, "System Volume Information/i", b"x");

    let mut last = (0, 0);
    let r = files::save(&drive, &pc, "2026-12-09 22-04", &mut |a, b| last = (a, b));
    let s = r.unwrap();
    let names: Vec<&str> = s.list.iter().map(|e| e.name.as_str()).collect();
    check("files: all but @MainMem and the computer's own, mpm.bin first", s.count() == all.len() && names[0] == "mpm.bin" && names.contains(&"EMPTY") && !names.iter().any(|n| n.contains("Main") || n.contains("System")), format!("{names:?}"));
    check("files: on the computer byte for byte, hashes right", all.iter().all(|(n, d)| fs::read(s.files().join(n)).ok().as_ref() == Some(d)) && s.list.iter().filter(|e| !e.dir).all(|e| all.iter().any(|(n, d)| *n == e.name && payload::sha256_hex(d) == e.sha)), String::new());
    check("files: progress ends full; READ ME says how to do it by hand", last.0 == last.1 && last.1 > 1 && fs::read_to_string(s.folder.join("READ ME.txt")).is_ok_and(|t| t.contains("choose USB Flash") && t.contains("CGOS.g3a")), format!("{last:?}"));
    let s2 = files::save(&drive, &pc, "2026-12-09 22-04", &mut |_, _| {}).unwrap();
    check("files: a second backup never lands in the first one's folder", s2.folder != s.folder && s2.folder.is_dir(), String::new());

    // Back onto a fresh drive
    let fresh = base.join("fresh");
    fs::create_dir_all(&fresh).unwrap();
    let mut first = None;
    let r = files::put_back(&s, &fresh, 10_000_000, &mut || Ok(fresh.clone()), &mut |_, _| {
        // After each file: what's on the drive by then.
        first.get_or_insert_with(|| fs::read_dir(&fresh).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>());
    });
    check("files: back: everything there byte for byte, empty folder too", r == Ok(()) && all.iter().all(|(n, d)| fs::read(fresh.join(n)).ok().as_ref() == Some(d)) && fresh.join("EMPTY").is_dir(), format!("{r:?}"));
    check("files: back: mpm.bin went first", first.as_deref() == Some(&["mpm.bin".to_string()][..]), format!("{first:?}"));
    let mut writes = 0;
    let r = files::put_back(&s, &fresh, 0, &mut || Ok(fresh.clone()), &mut |_, _| writes += 1);
    check("files: back again with 0 free: files already there are left alone", r == Ok(()) && writes == s.list.iter().filter(|e| e.dir).count(), format!("{r:?}, {writes} steps"));

    // Stops
    let tiny = base.join("tiny");
    fs::create_dir_all(&tiny).unwrap();
    let r = files::put_back(&s, &tiny, 50_000, &mut || Ok(tiny.clone()), &mut |_, _| {});
    check("files: back: too little space: nothing copied", matches!(r, Err(Fail::NoSpace { .. })) && fs::read_dir(&tiny).unwrap().count() == 0, format!("{r:?}"));
    let other = base.join("other");
    fs::create_dir_all(&other).unwrap();
    let r = files::put_back(&s, &tiny, 10_000_000, &mut || Ok(other.clone()), &mut |_, _| {});
    check("files: back: a drive that kept nothing is noticed", matches!(r, Err(Fail::Write(..))), format!("{r:?}"));
    let _ = fs::remove_dir_all(&tiny);
    fs::create_dir_all(&tiny).unwrap();
    fs::write(s.files().join("CGOS.g3a"), b"changed").unwrap();
    let r = files::put_back(&s, &tiny, 10_000_000, &mut || Ok(tiny.clone()), &mut |_, _| {});
    check("files: back: a changed saved file: nothing copied", r == Err(Fail::Changed("CGOS.g3a".into())) && fs::read_dir(&tiny).unwrap().count() == 0, format!("{r:?}"));

    // A backup that isn't complete is no backup: save gives an error, so the window never gets to the write.
    let full = base.join("blocked");
    fs::write(&full, b"a file where the folder should go").unwrap();
    let r = files::save(&drive, &full, "x", &mut |_, _| {});
    check("files: save: no room on the computer -> error", matches!(r, Err(Fail::Computer(_))), format!("{:?}", r.err()));
    let grow = drive.join("CGOS.g3a");
    let mut n = 0;
    let r = files::save(&drive, &pc, "y", &mut |_, _| {
        n += 1;
        if n == all.len() {
            fs::write(&grow, rnd(100_001, 9)).unwrap(); // same size, other bytes: a misread
        }
    });
    check("files: save: a file that reads differently the second time -> error", matches!(r, Err(Fail::Read(ref n, _)) if n == "CGOS.g3a"), format!("{:?}", r.err()));
    let mut n = 0;
    let r = files::save(&drive, &pc, "z", &mut |_, _| {
        n += 1;
        if n == 2 * all.len() {
            fs::write(drive.join("late.txt"), b"new").unwrap();
        }
    });
    check("files: save: a file that shows up while copying -> error", matches!(r, Err(Fail::Read(..))), format!("{:?}", r.err()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&grow, fs::Permissions::from_mode(0o000)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            let r = files::save(&drive, &pc, "w", &mut |_, _| {});
            check("files: save: a file that can't be read -> error naming it", matches!(r, Err(Fail::Read(ref n, _)) if n == "CGOS.g3a"), format!("{:?}", r.err()));
        }
    }
    // Reopening with permission, without the password part: the line starts the app, and tells when it died.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = base.join("it's an app");
        fs::create_dir_all(&dir).unwrap();
        for (what, body, stays) in [("stays open", "echo \"$HOME|$USER\" > \"$0.env\"; exec sleep 4", true), ("dies at once", "exit 3", false)] {
            let exe = dir.join(what);
            fs::write(&exe, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let line = crate::device::reopen_line(&exe.to_string_lossy(), "/Users/o'neil", "o'neil");
            let ok = std::process::Command::new("/bin/sh").args(["-c", &line]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            check(&format!("permission: reopened app {what} -> {}", if stays { "ok" } else { "error" }), ok == stays, format!("{ok}"));
            if stays {
                let env = fs::read_to_string(dir.join("stays open.env")).unwrap_or_default();
                check("permission: it keeps the person's own home folder", env.trim() == "/Users/o'neil|o'neil", env);
            }
        }
    }
    let at = |exe: &str| crate::log::place(std::path::Path::new(exe), Some("/Users/you".into())).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    check("log: beside the app; for a Mac's .app in Library/Logs, not inside it", at("/a/casio-unlocked") == "/a/casio-unlocked.log" && at("/Applications/Casio Unlocked.app/Contents/MacOS/casio-unlocked") == "/Users/you/Library/Logs/casio-unlocked.log", at("/Applications/Casio Unlocked.app/Contents/MacOS/casio-unlocked"));
    check("permission: a Mac needs root to write, nothing else does", crate::device::can_write() == (!cfg!(target_os = "macos") || is_root()), String::new());
    let _ = fs::remove_dir_all(&base);
}

fn is_root() -> bool {
    #[cfg(unix)]
    return unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    return false;
}

/// The calculator's error log on a plain folder standing in for the calc's drive: what is sent, and that it is
/// emptied only after a confirmed send.
fn calclog_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::calclog::{self as cl, State};
    use std::fs;

    let base = std::env::temp_dir().join(format!("cu-selftest-calclog-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let p = base.join(cl::NAME);
    // As CG100+ writes it: the head, two records, then line ends up to the next 4 KB.
    let mut full = b"CG100P.LOG 1\n== 2026-12-20 10:00:00 crash\nbuild v1 normal, OS 02.20.0000\nin Calculate, screen 0030ADC6\n\n\
== 2026-12-20 10:05:00 error\nbuild v1 normal, OS 02.20.0000\nfile write failed: -11, 796 bytes, CG100P.VAR\n\n"
        .to_vec();
    full.resize(4096, b'\n');
    let put = |d: &[u8]| fs::write(&p, d).unwrap();
    let on = || fs::read(&p).unwrap();

    check("calculator log: none there: nothing to send", cl::read(&base).is_none(), String::new());
    for (what, d) in [("empty", vec![]), ("not CG100+'s", b"my own notes\n== x crash\n".to_vec()), ("no records", b"CG100P.LOG 1\n\n\n".to_vec()), ("another version", b"CG100P.LOG 2\n== x crash\n".to_vec()), ("far too big", [&full[..], &vec![b'x'; 70_000][..]].concat())] {
        put(&d);
        check(&format!("calculator log: {what}: not sent, left as it is"), cl::read(&base).is_none() && on() == d, String::new());
    }

    let st = State::new();
    put(&full);
    let d = cl::read(&base).unwrap();
    check("calculator log: read whole", d == full, format!("{} bytes", d.len()));
    let mut got = (String::new(), String::new());
    let r = cl::deliver(&st, &base, d.clone(), |h, t| {
        got = (h.into(), t.into());
        false
    });
    check("calculator log: no internet: kept on the calculator", !r && on() == full, String::new());
    check("calculator log: the message counts the records", got.0 == "calculator log: 1 crash, 1 error", got.0.clone());
    check("calculator log: the text goes without the filling", got.1.as_bytes() == [full.trim_ascii_end(), b"\n"].concat(), format!("{} bytes", got.1.len()));
    let mut there = vec![];
    let r = cl::deliver(&st, &base, d.clone(), |_, _| {
        there = on();
        true
    });
    check("calculator log: sent: emptied, and not before", r && there == full && on().is_empty(), String::new());
    check("calculator log: emptied: nothing to send next time", cl::read(&base).is_none(), String::new());
    // Put files back brings the file that was sent back from the computer.
    put(&full);
    let mut asked = false;
    let r = cl::deliver(&st, &base, d.clone(), |_, _| {
        asked = true;
        true
    });
    check("calculator log: the same one again: emptied, not sent twice", r && !asked && on().is_empty(), String::new());

    let st = State::new();
    put(&full);
    let more = [&full[..], b"== 2026-12-20 11:00:00 crash\n"].concat();
    let r = cl::deliver(&st, &base, d.clone(), |_, _| {
        put(&more);
        true
    });
    check("calculator log: a record added since it was read: kept", r && on() == more, String::new());

    let st = State::new();
    put(&full);
    let hold = cl::job(&st);
    let r = cl::deliver(&st, &base, d.clone(), |_, _| true);
    check("calculator log: sent while a copy runs: the drive isn't touched", r && on() == full, String::new());
    cl::empty_if_sent(&st, &base);
    drop(hold);
    check("calculator log: ... and the copy empties it before it ejects", on().is_empty(), String::new());
    let st = State::new();
    put(&full);
    cl::empty_if_sent(&st, &base);
    check("calculator log: never emptied without a send", on() == full, String::new());
    let mut inner = true;
    cl::deliver(&st, &base, d.clone(), |_, _| {
        inner = cl::deliver(&st, &base, d.clone(), |_, _| true);
        false
    });
    check("calculator log: one send at a time", !inner && on() == full, String::new());
    let t = cl::text(b"CG100P.LOG 1\n== a crash\x00\xff\x1b[31m\r\n\n\n");
    check("calculator log: only text goes out", t == "CG100P.LOG 1\n== a crash?\u{fffd}?[31m\n", format!("{t:?}"));
    let _ = fs::remove_dir_all(&base);
}

/// The Apps step on a plain folder standing in for the calc's drive.
fn apps_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::payload::{APPS, CG100P_CFG, Menu, menu_kind};
    use std::fs;

    for a in APPS {
        for f in a.files {
            let d = payload::get(f);
            check(&format!("apps: {f} unpacks, SHA-256 ok, size listed"), d.as_ref().is_ok_and(|d| d.len() as u64 == payload::size(f)), format!("{} B", payload::size(f)));
        }
    }
    check("apps: CG100+ isn't in the list (it has its own section), nothing is picked", APPS.iter().all(|a| !a.files.contains(&"CGOS.g3a")) && apps::no_picks().len() == APPS.len() && apps::no_picks().iter().all(|p| !p), String::new());
    check("apps: Science isn't one of them any more (CG100+ has its pages)", APPS.iter().all(|a| a.key != "science"), String::new());
    let strip = image::load_from_memory(include_bytes!("../assets/apps.png")).unwrap();
    check("apps: an icon for every app", strip.height() as usize == 40 * APPS.len(), format!("{} apps, {} dots", APPS.len(), strip.height()));
    let m876 = payload::get("menu-876.bin").unwrap();
    let m875 = payload::get("menu-875.bin").unwrap();
    check("apps: menu read from mpm.bin (none / 1.1), 875 gets the same menu", menu_kind(None) == Menu::Missing && menu_kind(Some(&m876)) == Menu::Ok && m875 == m876, String::new());
    let old = b"an old add-in menu".to_vec();
    let one: Vec<bool> = APPS.iter().map(|a| a.key == "pips").collect();
    check("apps: Games and apps copies no menu", apps::plan(None, &one) == [("Pips.g3a", "Pips.g3a")], String::new());
    check("apps: 875 gets only its menu", apps::plan(Some(Kit::M875.menu_bin()), &apps::no_picks()) == [("menu-875.bin", "mpm.bin")], String::new());

    let base = std::env::temp_dir().join(format!("cu-selftest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let cfg = b"CG100+ settings from the user".to_vec();
    let save = b"someone's save".to_vec();

    // Jailbreak path on a drive with the 875 menu, CG100+'s settings and a save file: everything lands.
    let drive = base.join("full");
    fs::create_dir_all(&drive).unwrap();
    fs::write(drive.join(CG100P_CFG), &cfg).unwrap();
    fs::write(drive.join("Maverick.sav"), &save).unwrap();
    fs::write(drive.join("mpm.bin"), &old).unwrap();
    fs::write(drive.join("CGOS.g3a"), b"an older CG100+").unwrap(); // games never touch it
    let all = vec![true; APPS.len()];
    let plan = apps::plan(Some("menu-876.bin"), &all);
    let look = apps::look(&drive, 20_000_000);
    check("apps: fake drive: unknown menu seen", look.menu == Menu::Ok && look.menu_is.is_none(), String::new());
    let files: Vec<_> = plan.iter().map(|&(s, d)| crate::storage::Copy { name: d.into(), data: payload::get(s).unwrap() }).collect();
    let exact = crate::storage::bytes_needed(&drive, &files);
    check("apps: space from sizes = space from bytes", look.need(&plan) == exact, format!("{exact} B"));
    let r = apps::install(&drive, 20_000_000, &plan, &mut |_, _| {});
    check("apps: copy into fake drive", r.is_ok(), format!("{r:?}"));
    let landed = plan.iter().all(|&(s, d)| fs::read(drive.join(d)).ok() == payload::get(s).ok());
    check(&format!("apps: all {} files landed byte for byte", plan.len()), landed, String::new());
    check("apps: CG100P.CFG survives", fs::read(drive.join(CG100P_CFG)).ok() == Some(cfg.clone()), String::new());
    check("apps: other files survive, old menu kept as mpm.bin.bak", fs::read(drive.join("Maverick.sav")).ok() == Some(save) && fs::read(drive.join("CGOS.g3a")).ok().as_deref() == Some(&b"an older CG100+"[..]) && fs::read(drive.join("mpm.bin.bak")).ok() == Some(old), String::new());
    let again = apps::look(&drive, 0);
    check("apps: second look: all installed, needs 0", (0..APPS.len()).all(|i| again.installed(i)) && again.need(&plan) == 0, String::new());
    check("apps: copying again with 0 free is fine (nothing to write)", apps::install(&drive, 0, &plan, &mut |_, _| {}).is_ok() && fs::read(drive.join(CG100P_CFG)).ok() == Some(cfg.clone()), String::new());

    // eActivity is two files: with one of them old or missing it isn't installed, and picking it again mends that.
    let ea = APPS.iter().position(|a| a.key == "eactivity").unwrap();
    let pick: Vec<bool> = (0..APPS.len()).map(|i| i == ea).collect();
    let both = apps::plan(None, &pick);
    let mended = ["EACT.g3a", both[0].1].iter().all(|n| {
        fs::write(drive.join(n), b"another build's").unwrap();
        let bad = !apps::look(&drive, 0).installed(ea);
        let r = apps::install(&drive, 20_000_000, &both, &mut |_, _| {});
        let one = r.is_ok() && apps::look(&drive, 0).installed(ea);
        fs::remove_file(drive.join(n)).unwrap();
        let gone = !apps::look(&drive, 0).installed(ea);
        bad && one && gone && apps::install(&drive, 20_000_000, &both, &mut |_, _| {}).is_ok() && apps::look(&drive, 0).installed(ea)
    });
    // Its part is CGEACT.CGP or .CGEACT.CGP, as the add-in in payload/ wants it: the other name is an old copy.
    let (now, was) = if both[0].1 == "CGEACT.CGP" { ("CGEACT.CGP", ".CGEACT.CGP") } else { (".CGEACT.CGP", "CGEACT.CGP") };
    let near = [".CGMINE.CGP", "CGEACT.CGX", "CGMATHS.CGP"];
    for n in near.iter().chain([&was]) {
        fs::write(drive.join(n), b"an old copy").unwrap();
    }
    fs::remove_file(drive.join(now)).unwrap();
    let full = apps::install(&drive, 10, &both, &mut |_, _| {});
    let kept = matches!(full, Err(apps::Fail::NoSpace { .. })) && drive.join(was).exists();
    let other = apps::install(&drive, 20_000_000, &apps::plan(Some("menu-876.bin"), &apps::no_picks()), &mut |_, _| {}).is_ok() && drive.join(was).exists();
    let r = apps::install(&drive, 20_000_000, &both, &mut |_, _| {});
    check("apps: eActivity's part under its other name goes once the new one is there, nothing else does", kept && other && r.is_ok() && !drive.join(was).exists() && drive.join(now).exists() && near.iter().all(|n| drive.join(n).exists()), format!("{kept} {other} {r:?}"));
    // Not enough room for the old copy and the new one: the old one makes room, but only when that is enough.
    let part = payload::size(now);
    fs::remove_file(drive.join(now)).unwrap();
    fs::write(drive.join(was), vec![7u8; (part.div_ceil(4096) as usize - 3) * 4096]).unwrap();
    let small = apps::install(&drive, 8192, &both, &mut |_, _| {});
    let stays = matches!(small, Err(apps::Fail::NoSpace { .. })) && drive.join(was).exists() && !drive.join(now).exists();
    let need = apps::look(&drive, 0).need(&both);
    let r = apps::install(&drive, 12288, &both, &mut |_, _| {});
    check("apps: a full calculator: eActivity's old part makes room for the new one, or nothing changes", stays && need == 12288 && r.is_ok() && !drive.join(was).exists() && apps::look(&drive, 0).installed(ea), format!("{stays} {need} {r:?}"));
    check("apps: eActivity goes on with its part, the part first", both == [(now, now), ("EACT.g3a", "EACT.g3a")] && mended, format!("{both:?}"));

    // Add apps on a nearly full drive: refused before anything is written.
    let drive = base.join("small");
    fs::create_dir_all(&drive).unwrap();
    fs::write(drive.join(CG100P_CFG), &cfg).unwrap();
    fs::write(drive.join("mpm.bin"), &m876).unwrap();
    let plan = apps::plan(None, &all);
    let free = 1_000_000;
    let look = apps::look(&drive, free);
    check("apps: space check refuses before Copy", look.need(&plan) > free, format!("needs {} B, {free} free", look.need(&plan)));
    let r = apps::install(&drive, free, &plan, &mut |_, _| {});
    let names: Vec<_> = fs::read_dir(&drive).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    check("apps: copy refuses too, nothing written", matches!(r, Err(apps::Fail::NoSpace { .. })) && names.len() == 2 && fs::read(drive.join(CG100P_CFG)).ok() == Some(cfg), format!("{names:?}"));
    let one = apps::plan(None, &one);
    let free = crate::storage::extra("Pips.g3a", payload::size("Pips.g3a"), None) + 100_000;
    let look = apps::look(&drive, free);
    check("apps: one app fits where all of them don't", look.need(&plan) > free && look.need(&one) <= free && apps::install(&drive, free, &one, &mut |_, _| {}).is_ok(), format!("{free} B free"));

    // Games and apps brings our older loaders up to date and leaves others alone.
    use crate::layout::BIG_BYTES;
    let drive = base.join("big");
    fs::create_dir_all(&drive).unwrap();
    // The real old loaders aren't in this build; a stand-in with its hash in a list of the same shape.
    let old_loader = b"a loader from 0.5.17".to_vec();
    fs::write(drive.join("mpm.bin"), &old_loader).unwrap();
    let look = apps::look_sized(&drive, 14_000_000, BIG_BYTES);
    let list = payload::old_loaders();
    let fake = payload::sha256_hex(&old_loader);
    check("apps: old loader list: 7 SHA-256s, all named in the list's OS entry, not this build's loader, nor a menu that isn't ours", list.len() == 7 && crate::cgplus::built_in().os.is_some_and(|o| list.iter().all(|h| o.loaders.iter().any(|x| x == h)) && !o.loaders.contains(&payload::sha256_hex(&m876))) && list.iter().all(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())) && !payload::old_loader(&m876) && !payload::old_loader(b"an old add-in menu") && !look.old_loader && payload::old_loader_in(&old_loader, &[fake.as_str()]), String::new());
    let r = apps::install(&drive, 14_000_000, &apps::plan(Some("menu-876.bin"), &apps::no_picks()), &mut |_, _| {});
    check("apps: the new loader lands, the old one kept as .bak", r.is_ok() && fs::read(drive.join("mpm.bin")).ok().as_ref() == Some(&m876) && fs::read(drive.join("mpm.bin.bak")).ok() == Some(old_loader), format!("{r:?}"));

    let _ = fs::remove_dir_all(&base);
}

/// The notes for eActivity (src/notes.rs) on a folder standing in for the drive.
fn notes_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::notes::{self, DIR, RECORD};
    use crate::storage::extra;
    use std::fs;

    let p = notes::pack();
    let ids: Vec<&str> = p.units.iter().map(|u| u.id.as_str()).collect();
    let pages = p.pages.iter().filter(|p| p.path.ends_with(".G4E")).count();
    check("notes: the pages are there, a tick a subject, the Notes app's folders with one each", pages > 100 && ids.contains(&"CHEM") && ids.contains(&"NOTES/MATHS") && !ids.contains(&"NOTES") && p.units.iter().all(|u| !u.title.is_empty() && u.pages > 0), format!("{pages} pages: {ids:?}"));
    let name = |n: &str| n.split_once('.').is_some_and(|(s, e)| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') && (e == "G4E" || n == "TITLE.TXT"));
    check("notes: names the calculator takes, at most three folders deep", p.pages.iter().all(|p| p.path.split('/').count() <= 3 && p.path.rsplit('/').next().is_some_and(name) && !p.data.is_empty()), String::new());
    let (Some(chem), Some(maths)) = (ids.iter().position(|i| *i == "CHEM"), ids.iter().position(|i| *i == "NOTES/MATHS")) else { return };

    let base = std::env::temp_dir().join(format!("cu-selftest-notes-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    // What a folder of files takes in whole clusters, folders too.
    fn room(d: &std::path::Path) -> u64 {
        fs::read_dir(d).unwrap().flatten().map(|e| if e.path().is_dir() { 4096 + room(&e.path()) } else { extra("", e.metadata().unwrap().len(), None) }).sum()
    }
    let pick = |on: &[usize]| (0..ids.len()).map(|i| on.contains(&i)).collect::<Vec<bool>>();
    let go = |root: &std::path::Path, on: &[bool], free: u64| {
        let plan = notes::plan(root, on).map_err(|e| e.to_string())?;
        notes::install(root, free, &plan, &mut |_| {}).map(|_| plan)
    };
    let ours = |f: &str| p.pages.iter().find(|p| p.path == f).map(|p| p.data.clone());
    let at = |root: &std::path::Path, f: &str| fs::read(root.join(DIR).join(f)).ok();
    let of = |id: &str| p.pages.iter().filter(|p| p.path.starts_with(&format!("{id}/"))).map(|p| p.path.as_str()).collect::<Vec<_>>();

    // Beside pages of the person's own, on a calculator that never had them.
    let drive = base.join("calc");
    fs::create_dir_all(drive.join(DIR).join("CHEM")).unwrap();
    let own = [("MINE.G4E", "a page of mine"), ("CHEM/MYLAB.G4E", "my lab"), ("CHEM/OTHER.TMP", "no page of ours")];
    own.iter().for_each(|(n, t)| fs::write(drive.join(DIR).join(n), t).unwrap());
    let mine = || own.iter().all(|(n, t)| at(&drive, n).as_deref() == Some(t.as_bytes()));
    let on = pick(&[chem, maths]);
    let need = notes::need(&notes::on_drive(&drive), &on);
    let before = room(&drive);
    let short = notes::plan(&drive, &on).map(|p| p.need).unwrap_or(0);
    let r = go(&drive, &on, short.saturating_sub(1));
    check("notes: one byte short: refused, nothing written", short > 0 && r.is_err() && room(&drive) == before && !drive.join(RECORD).exists(), format!("needs {short}"));
    let r = go(&drive, &on, short);
    let took = room(&drive) - before;
    let all: Vec<&str> = of("CHEM").into_iter().chain(of("NOTES/MATHS")).chain(["NOTES/TITLE.TXT"]).collect();
    check("notes: two subjects land byte for byte, with their folders' titles", r.is_ok() && all.iter().all(|f| at(&drive, f) == ours(f)), format!("{} files, {:?}", all.len(), r.as_ref().err()));
    check("notes: no other subject does, nothing is left over, and the person's own files stay", mine() && !drive.join(DIR).join("NOTES/FURTHER").exists() && !crate::files::scan(&drive).unwrap().iter().any(|e| e.name.ends_with(".TMP") && e.name != "EACT/CHEM/OTHER.TMP"), String::new());
    check("notes: they take no more room than was said, and it is said the same before the copy", took <= short && need >= took && need <= took + 65536, format!("took {took}, said {need}, checked {short}"));
    let sizes = notes::on_drive(&drive);
    check("notes: seen as there, the others not; again they need nothing", notes::installed(&sizes, chem) && notes::installed(&sizes, maths) && (0..ids.len()).filter(|i| notes::installed(&sizes, *i)).count() == 2 && notes::need(&sizes, &on) == 0, String::new());
    check("notes: again on a full calculator: nothing to write", go(&drive, &on, 0).is_ok_and(|p| p.put.is_empty() && p.kept.is_empty()), String::new());

    // Changed on the calculator: it stays, and is named. Also when the page is one this app never put there.
    let (a, b) = (of("CHEM")[0], of("CHEM")[1]);
    fs::write(drive.join(DIR).join(a), b"changed by hand").unwrap();
    fs::remove_file(drive.join(DIR).join(b)).unwrap();
    let r = go(&drive, &on, 1 << 20);
    check("notes: a page changed on the calculator stays and is named, a missing one comes back", r.as_ref().is_ok_and(|p| p.kept == [a] && p.put.len() == 1) && at(&drive, a).as_deref() == Some(b"changed by hand") && at(&drive, b) == ours(b), String::new());
    let r = go(&drive, &on, 1 << 20);
    check("notes: and so it does the next time", r.is_ok_and(|p| p.kept == [a] && p.put.is_empty()) && at(&drive, a).as_deref() == Some(b"changed by hand"), String::new());
    fs::write(drive.join(DIR).join(a), ours(a).unwrap()).unwrap();

    // What an earlier version put there: replaced when it has another text now, taken off when its name is gone. The record is
    // made as that version would have made it.
    let (old, left) = (b"what the page said before".to_vec(), "CHEM/99GONE.G4E");
    fs::write(drive.join(DIR).join(b), &old).unwrap();
    fs::write(drive.join(DIR).join(left), &old).unwrap();
    let rec = fs::read_to_string(drive.join(RECORD)).unwrap_or_default();
    let line = |f: &str| format!("{}\r\n", notes::mark(f, &old));
    fs::write(drive.join(RECORD), rec.replacen("[CHEM]\r\n", &format!("[CHEM]\r\n{}{}", line(b), line(left)), 1)).unwrap();
    let r = go(&drive, &on, 1 << 20);
    check("notes: an earlier version's page is replaced, one that is no more goes, the person's stay", r.is_ok_and(|p| p.kept.is_empty() && p.gone == [left]) && at(&drive, b) == ours(b) && at(&drive, left).is_none() && mine(), String::new());
    let r = go(&drive, &pick(&[maths]), 0);
    fs::write(drive.join(DIR).join(b), &old).unwrap();
    let again = go(&drive, &on, 1 << 20);
    check("notes: the record forgets old versions, and keeps the subjects that weren't ticked", r.is_ok() && again.is_ok_and(|p| p.kept == [b]) && fs::read_to_string(drive.join(RECORD)).is_ok_and(|t| t.contains("[CHEM]") && t.contains("[NOTES/MATHS]")), String::new());

    // The cable pulled at any point: the next copy finishes it and takes nothing for the person's.
    let mut ok = true;
    for stop in [0, 1, 5, 11, 30, 49] {
        let root = base.join(format!("cut{stop}"));
        fs::create_dir_all(&root).unwrap();
        let plan = notes::plan(&root, &on).unwrap();
        let mut n = 0;
        let cut = notes::install_until(&root, 1 << 30, &plan, &mut |_| {}, &mut || {
            n += 1;
            if n > stop { Err(std::io::Error::other("cable")) } else { Ok(()) }
        });
        let r = go(&root, &on, 1 << 30);
        ok &= cut.is_err() && r.is_ok_and(|p| p.kept.is_empty()) && all.iter().all(|f| at(&root, f) == ours(f)) && !crate::files::scan(&root).unwrap().iter().any(|e| e.name.ends_with(".TMP"));
    }
    check("notes: cut off anywhere, the next copy finishes it", ok, String::new());

    // Together with the apps: one space check, and nothing of either when it fails.
    let root = base.join("both");
    fs::create_dir_all(&root).unwrap();
    let list = [("Pips.g3a", "Pips.g3a")];
    let n = notes::plan(&root, &on).unwrap().need + extra("", payload::size("Pips.g3a"), None);
    let r = apps::install_with(&root, n - 1, &list, &[], &on, &mut |_, _| {});
    let refused = matches!(r, Err(apps::Fail::NoSpace { need, .. }) if need == n) && fs::read_dir(&root).unwrap().count() == 0;
    let mut last = (0, 0);
    let mut steady = true;
    let r = apps::install_with(&root, n, &list, &[], &on, &mut |a, t| {
        steady &= a >= last.0 && a <= t && (last.1 == 0 || last.1 == t);
        last = (a, t);
    });
    check("notes: with an app: one space check for both, then both, and one bar for both", refused && r.is_ok_and(|d| d.notes == all.len() + 1 && d.kept.is_empty()) && root.join("Pips.g3a").exists() && at(&root, a) == ours(a) && steady && last.0 == last.1, format!("needs {n}, bar {last:?}"));
    check("notes: without a tick nothing is made", apps::install_with(&base, 0, &[], &[], &pick(&[]), &mut |_, _| {}).is_ok() && !base.join(DIR).exists() && !base.join(RECORD).exists(), String::new());
    let _ = fs::remove_dir_all(&base);
}

fn usb_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::device::{Usb, classify};
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    check("USB modes: OS Update, add-in link (same 6102), USB Flash, none", classify(&s(&["6102"]), false) == Usb::Update && classify(&s(&["6101"]), false) == Usb::Update && classify(&s(&["6102"]), true) == Usb::Link && classify(&s(&["6103"]), false) == Usb::Storage && classify(&[], false) == Usb::None, String::new());
}

/// The time left, against a write that starts four times too slow and one that is slower than any seen.
fn time_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::ui::seconds_left;
    // p of the bar after t seconds: the first 40 seconds do what 10 should, then full speed (460 s for all of it).
    let slow_start = |t: f32| if t < 40. { t / 4. / 460. } else { (t - 30.) / 460. };
    let worst = (6..460).filter_map(|t| seconds_left(Some(460.), t as f32, 0., slow_start(t as f32)).map(|s| s / (490. - t as f32))).fold((f32::MAX, 0f32), |(a, b), x| (a.min(x), b.max(x)));
    check("time left: a slow start doesn't make it more than half too long", worst.0 > 0.8 && worst.1 < 1.5, format!("{worst:?}"));
    let at = |p: f32| seconds_left(Some(60.), p * 360., 0., p).unwrap_or(0.) / (360. * (1. - p));
    check("time left: a slow calculator's own speed counts alone after a fifth", (at(0.21) - 1.).abs() < 0.01 && (at(0.8) - 1.).abs() < 0.01, format!("{} {}", at(0.21), at(0.8)));
    check("time left: nothing known, nothing said", seconds_left(None, 3., 0., 0.01).is_none() && seconds_left(None, 10., 0., 0.1).is_some() && seconds_left(Some(9.), 1., 0., 1.).is_none(), String::new());
}

/// CG100+ on its own (src/cgplus.rs): the list, what is on a drive, which screen, choices, the copy cut off at every
/// step, and no internet. The parts here are made up: nothing in the app may know a part by name.
fn cgplus_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::cgplus::*;
    use crate::device::Usb;
    use crate::layout::{BIG_BYTES, STOCK_BYTES};
    use std::fs;
    use std::io;
    use std::path::Path;

    let base = std::env::temp_dir().join(format!("cu-selftest-plus-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (cache, web) = (base.join("cache"), base.join("web"));
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(&web).unwrap();

    // --- the list inside the app
    let own = built_in();
    let mut names = vec![];
    for f in own.parts.iter().flat_map(|p| &p.files).chain([&own.loader]) {
        let d = bytes(&cache, f);
        names.push((f.name.clone(), d.is_some_and(|d| d.len() as u64 == f.size)));
    }
    check("cg100+: the app's own list: every file is in the app, right size", names.len() >= 2 && names.iter().all(|n| n.1), format!("{} {names:?}", own.version));
    let v = |sha: &str| own.version_of(sha).map(str::to_string);
    check(
        "cg100+: 1.0.0, 1.0.1 and 1.0.2 are recognised, both builds",
        ["cde48e67906340644a5e7eaf30ea19b620e9fe68c80adc094a1d24ff45c9b73f", "a8ca6024b383af6934010adfae8d8e36c54428b2ccc75cf79ff39581e687ac53"].iter().all(|s| v(s).as_deref() == Some("1.0.0"))
            && ["88e756091e23017e92b5adaf89d5a3bc9f00b586e13e781197ce7c2fd10c911f", "88507741fdd03ee4332c82d5faead5bf288eea05dc6574606473a71c1f83566f"].iter().all(|s| v(s).as_deref() == Some("1.0.1"))
            && ["209fe4b3dfc2bd0d1adceb238a405f7cad9385f8f5aa80c02a776797276a387d", "d20938e6ae1d5239fe35a69a3850cde808a301e9179a21015029ef5042cad484"].iter().all(|s| v(s).as_deref() == Some("1.0.2")),
        String::new(),
    );

    // --- made-up versions: a core and three parts, as PARTS-FORMAT.md has them
    let core = |set: &str, n: usize| -> Vec<u8> {
        let mut d = vec![0x5Au8; n];
        d[..8].copy_from_slice(&[0xaa, 0xac, 0xbd, 0xaf, 0x90, 0x88, 0x9a, 0x8d]);
        d[0x10..0x14].copy_from_slice(&(!(n as u32)).to_be_bytes());
        let id = format!("CGSET:{set}");
        d[0x7000..0x7000 + id.len()].copy_from_slice(id.as_bytes());
        d
    };
    let part = |set: &str, n: usize, fill: u8| -> Vec<u8> {
        let mut d = vec![fill; n];
        d[..8].copy_from_slice(b"CGPARTS\x01");
        d[8..12].copy_from_slice(&(n as u32).to_be_bytes());
        d[0x10..0x18].copy_from_slice(set.as_bytes());
        d
    };
    type Files = Vec<(&'static str, Vec<u8>)>;
    let build = |set: &str, k: usize| -> Files {
        vec![("CGOS.g3a", core(set, 700_000 + k)), ("CGAAA.CGP", part(set, 300_000 + k, 1)), ("CGBBB.CGP", part(set, 200_000 + k, 2)), ("CGCCC.CGP", part(set, 100_000 + k, 3)), ("mpm.bin", vec![k as u8; 14_000])]
    };
    let text = |ver: &str, set: &str, b: &Files, extra: &str| -> String {
        let f = |i: usize| format!(r#"{{"name":"{}","size":{},"sha256":"{}","build":"{set}","url":"https://example.org/{ver}-{}"}}"#, b[i].0, b[i].1.len(), payload::sha256_hex(&b[i].1), b[i].0);
        format!(
            r#"{{"format":1,"version":"{ver}","date":"2026-12-24","news":["one","two"],"loader":{},{extra}"parts":[
              {{"id":"core","title":"CG100+","about":"a","needed":true,"on":true,"files":[{}]}},
              {{"id":"aaa","title":"A","about":"a","needed":true,"on":true,"files":[{}]}},
              {{"id":"bbb","title":"B","about":"a","needed":false,"on":true,"files":[{}]}},
              {{"id":"ccc","title":"C","about":"a","needed":false,"on":false,"needs":["bbb"],"files":[{}]}}],
              "known":[{{"version":"1.0.2","sha256":"{}"}}]}}"#,
            f(4), f(0), f(1), f(2), f(3), payload::sha256_hex(b"an old CG100+")
        )
    };
    let (b1, b2) = (build("0000aaaa", 1), build("0000bbbb", 5000));
    let (t1, t2) = (text("2.0.0", "0000aaaa", &b1, ""), text("2.1.0", "0000bbbb", &b2, ""));
    let (l1, l2) = (parse_list(&t1).expect("list 1"), parse_list(&t2).expect("list 2"));
    for (_, d) in b1.iter().chain(&b2) {
        fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
    }

    // --- a damaged list
    let sha = payload::sha256_hex(&b1[0].1);
    let sw = |a: &str, b: &str| parse_list(&t1.replacen(a, b, 1));
    let wrong = [
        ("cut short", parse_list(&t1[..t1.len() - 4])),
        ("empty", parse_list("")),
        ("a web page", parse_list("<html>Not Found</html>")),
        ("no format", sw("\"format\":1,", "")),
        ("a bad version", sw("2.0.0", "newest")),
        ("a short SHA-256", sw(&sha, "abc")),
        ("size 0", sw("\"size\":700001", "\"size\":0")),
        ("a huge size", sw("\"size\":700001", "\"size\":70000100")),
        ("http", sw("https://", "http://")),
        ("a file outside the drive", sw("CGAAA.CGP", "../A.CGP")),
        ("a full path", sw("CGAAA.CGP", "/A.CGP")),
        ("their settings", sw("CGAAA.CGP", "CG100P.CFG")),
        ("the same file twice", sw("\"CGAAA.CGP\"", "\"CGBBB.CGP\"")),
        ("no core", sw("\"CGOS.g3a\"", "\"CGXX.g3a\"")),
        ("a need that isn't there", sw("[\"bbb\"]", "[\"zzz\"]")),
        ("the same id twice", sw("\"id\":\"aaa\"", "\"id\":\"bbb\"")),
    ];
    let took: Vec<_> = wrong.iter().filter(|w| !matches!(w.1, Err(Bad::Damaged(_)))).map(|w| w.0).collect();
    check("cg100+: a damaged list is refused (16 cases)", took.is_empty(), format!("{took:?}"));
    check("cg100+: a list for a later app says so", sw("\"format\":1", "\"format\":2") == Err(Bad::NeedsNewerApp), String::new());
    let theirs = ["CG100P.CFG", "cg100p.var", "CG100P.LOG", "mpm.bin", "MPM.BIN", "CGSUBJ.TXT", "My files/a.txt", "CUDB/A.TXT", "CGPLUS.INF", "a/b/c.txt", "", ".", "..", "toolongname.g3a", "CGNEW00.TMP"];
    let took: Vec<_> = theirs.iter().filter(|n| legal(n)).collect();
    let dots = [".CG100P.CFG", ".CGNEW01.TMP", ".CGNEW01.CGP", ".CGP", "..CGAAA.CGP", ".CGAAA.g3a", ".Trashes", ".MINE.CGP", ".CGTOOLONG.CGP", "My/.CGAAA.CGP", ".CGAAA.CGP/x"];
    let took_dots: Vec<_> = dots.iter().filter(|n| legal(n)).collect();
    check("cg100+: a dot in front is fine for CG100+'s part files and for nothing else", took_dots.is_empty() && legal(".CGPYTHON.CGP") && legal(".CGLANGVI.CGP"), format!("{took_dots:?}"));
    check("cg100+: names that may never be written or removed", took.is_empty() && legal("CGPYTHON.CGP") && legal("CGOS.g3a"), format!("{took:?}"));

    // --- which list wins
    // (newer than any CG100+ this app will ever hold)
    let net = best(own.clone(), Some(List { version: "99.0.0".into(), ..l1.clone() }));
    check("cg100+: a newer list wins over the app's, and still knows the app's version", net.version == "99.0.0" && own.parts[0].files.iter().all(|f| net.version_of(&f.sha256) == Some(own.version.as_str())), String::new());
    let at = |v: &str| List { version: v.into(), ..l1.clone() };
    check("cg100+: 2.0.2.1 wins over 2.0.2 on the net, 2.0.3 over 2.0.2.1", best(at("2.0.2.1"), Some(at("2.0.2"))).version == "2.0.2.1" && best(at("2.0.2.1"), Some(at("2.0.3"))).version == "2.0.3", String::new());
    check("cg100+: the app's own wins when it is later, or alone", best(l2.clone(), Some(l1.clone())).version == "2.1.0" && best(own.clone(), None) == own, String::new());

    // --- the cache
    keep(&cache, &t2, &l2);
    check("cg100+: the list is kept; files no list needs go, the others stay", kept(&cache).as_ref() == Some(&l2) && !cache.join(&sha).exists() && missing(&cache, &l2.parts.iter().flat_map(|p| &p.files).collect::<Vec<_>>()).is_empty(), String::new());
    for (_, d) in &b1 {
        fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
    }
    fs::write(cache.join("cgplus.json"), &t2[..200]).unwrap();
    check("cg100+: a damaged kept list is no list", kept(&cache).is_none(), String::new());
    let f = &l1.parts[1].files[0];
    let mut bad = b1[1].1.clone();
    bad[5000] ^= 1;
    fs::write(cache.join(&f.sha256), &bad).unwrap();
    check("cg100+: a damaged kept file isn't used and is dropped", bytes(&cache, f).is_none() && !cache.join(&f.sha256).exists(), String::new());
    let one = |url: String| vec![PFile { url, ..f.clone() }];
    let r = fetch(&cache, &one("https://127.0.0.1:9/x".into()), "=https", &mut |_, _| {});
    check("cg100+: no internet: the download fails, nothing is left behind", r.is_err() && !cache.join(&f.sha256).exists() && fs::read_dir(&cache).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")), format!("{r:?}"));
    // Real downloads need curl, which Wine hasn't.
    if std::process::Command::new("curl").arg("--version").stdout(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) {
        // (Windows: file:///C:/...)
        let url = |n: &str| format!("file:///{}", web.join(n).display().to_string().replace('\\', "/").trim_start_matches('/'));
        fs::write(web.join("bad"), &bad).unwrap();
        fs::write(web.join("short"), &b1[1].1[..1000]).unwrap();
        fs::write(web.join("good"), &b1[1].1).unwrap();
        let r = ["bad", "short", "none"].map(|n| fetch(&cache, &one(url(n)), "=file", &mut |_, _| {}).is_err() && !cache.join(&f.sha256).exists());
        check("cg100+: a changed, short or missing download is refused", r == [true; 3], format!("{r:?}"));
        let r = fetch(&cache, &one(url("good")), "=file", &mut |_, _| {});
        check("cg100+: a good download is kept", r.is_ok() && bytes(&cache, f).as_ref() == Some(&b1[1].1), format!("{r:?}"));
    }
    fs::write(cache.join(&f.sha256), &b1[1].1).unwrap();

    // --- drives
    let own_loader = payload::sha256_hex(&b1[4].1);
    let look = |root: &Path, big: bool| apps::look_sized(root, 9_000_000, if big { BIG_BYTES } else { STOCK_BYTES });
    let show = |root: &Path, big: bool, l: &List| home(&Usb::Storage, true, Some(&look(root, big)), None, l);
    let drive = |n: &str, files: &[(&str, &[u8])]| {
        let p = base.join(n);
        fs::create_dir_all(&p).unwrap();
        for (n, d) in files {
            fs::write(p.join(n), d).unwrap();
        }
        p
    };
    let mine: &[(&str, &[u8])] = &[("CG100P.CFG", b"settings"), ("CG100P.VAR", b"variables"), ("NOTES.TXT", b"mine"), ("Pips.g3a", b"a game")];
    let safe = |root: &Path| mine.iter().all(|(n, d)| fs::read(root.join(n)).ok().as_deref() == Some(*d));
    let mpm = b1[4].1.as_slice();
    let old = b"an old CG100+".to_vec();
    // Whole enough to start: the app reads an add-in's own length.
    let mut old_core = core("00000000", 40_000);
    old_core[0x7000..0x700e].fill(0);
    let mut l1k = l1.clone();
    l1k.known.push((payload::sha256_hex(&old_core), "1.0.2".into()));
    let mut l1s = l1.clone();
    l1s.known.push((payload::sha256_hex(&old_core), "2.0.0".into()));
    let states = [
        ("nothing", home(&Usb::None, false, None, None, &l1), Home::Plug),
        ("OS Update", home(&Usb::Update, false, None, None, &l1), Home::OsMode),
        ("CG100+ open", home(&Usb::Link, false, None, None, &l1), Home::Open),
        ("unknown mode", home(&Usb::Other("6999".into()), false, None, None, &l1), Home::Strange("6999".into())),
        ("no drive yet", home(&Usb::Storage, false, None, None, &l1), Home::Reading),
        ("drive won't read", home(&Usb::Storage, true, None, Some("x"), &l1), Home::CantRead("x".into())),
        ("stock", show(&drive("stock", mine), false, &l1), Home::First),
        ("stock with CG100+ left on it", show(&drive("left", &[("CGOS.g3a", &old_core)]), false, &l1k), Home::First),
        ("our OS, install cut off before the menu", show(&drive("bare", mine), true, &l1), Home::Add),
        ("menu, no CG100+", show(&drive("menu", &[("mpm.bin", mpm)]), false, &l1), Home::Add),
        ("1.0.2", show(&drive("v102", &[("mpm.bin", mpm), ("CGOS.g3a", &old_core)]), true, &l1k), Home::Update(Some("1.0.2".into()))),
        ("a build nobody knows", show(&drive("test", &[("mpm.bin", mpm), ("CGOS.g3a", &old_core)]), true, &l1), Home::Update(None)),
        ("another build of this version", show(&drive("same", &[("mpm.bin", mpm), ("CGOS.g3a", &old_core)]), true, &l1s), Home::Update(Some("2.0.0".into()))),
        ("CG100+ cut short", show(&drive("cut", &[("mpm.bin", mpm), ("CGOS.g3a", &old_core[..30_000])]), true, &l1k), Home::Mend { cut: false }),
        ("not an add-in", show(&drive("junk", &[("mpm.bin", mpm), ("CGOS.g3a", &old)]), true, &l1), Home::Mend { cut: false }),
        ("2.0.0 by hand, all there", show(&drive("hand", &b1.iter().map(|(n, d)| (*n, d.as_slice())).collect::<Vec<_>>()), true, &l1), Home::Current("2.0.0".into())),
        ("2.0.0 by hand, a needed part missing", show(&drive("hand2", &[("mpm.bin", mpm), ("CGOS.g3a", &b1[0].1)]), true, &l1), Home::Partial),
        ("eActivity's own part file beside it", show(&drive("eact", &b1.iter().map(|(n, d)| (*n, d.as_slice())).chain([("CGEACT.CGP", b2[1].1.as_slice())]).collect::<Vec<_>>()), true, &l1), Home::Current("2.0.0".into())),
        ("a part from another build", show(&drive("mix", &[("mpm.bin", mpm), ("CGOS.g3a", &b1[0].1), ("CGAAA.CGP", &b2[1].1)]), true, &l1), Home::Mend { cut: false }),
        ("a part cut short", show(&drive("short", &[("mpm.bin", mpm), ("CGOS.g3a", &b1[0].1), ("CGAAA.CGP", &b1[1].1[..9000])]), true, &l1), Home::Mend { cut: false }),
    ];
    let bad: Vec<_> = states.iter().filter(|s| s.1 != s.2).map(|s| format!("{}: {:?}", s.0, s.1)).collect();
    check(&format!("cg100+: the first screen for {} states", states.len()), bad.is_empty(), format!("{bad:?}"));
    let os = |small: bool, h: &str| {
        let mut l = l1k.clone();
        l.os = Some(OsNeed { why: "why".into(), small, loaders: if h.is_empty() { vec![] } else { vec![h.into()] } });
        l
    };
    check(
        "cg100+: an OS write is asked for only when the list says so for this calculator",
        show(&base.join("v102"), false, &os(true, "")) == Home::NeedsOs("why".into()) && show(&base.join("v102"), true, &os(true, "")) == Home::Update(Some("1.0.2".into())) && show(&base.join("v102"), true, &os(false, &own_loader)) == Home::NeedsOs("why".into()),
        String::new(),
    );
    // An older loader of ours: whatever state its CG100+ is in, the OS comes first; not asked again under the new loader.
    let o = os(false, &own_loader);
    let mut newest = l1k.clone();
    newest.version = "1.0.1".into();
    newest.os = o.os.clone();
    let first = ["menu", "cut", "junk", "hand", "hand2", "mix"].map(|n| show(&base.join(n), true, &o));
    let new_loader: &[u8] = b"the new loader";
    let after = [("menu", vec![]), ("v102", old_core.clone())].map(|(n, c)| {
        let p = drive(&format!("{n}-after"), &[("mpm.bin", new_loader)]);
        if !c.is_empty() {
            fs::write(p.join("CGOS.g3a"), c).unwrap();
        }
        show(&p, true, &o)
    });
    check(
        "cg100+: an OS that is too old comes before a repair or a missing CG100+, isn't asked for twice, and not for a later CG100+ than the list's",
        first.iter().all(|h| *h == Home::NeedsOs("why".into())) && after == [Home::Add, Home::Update(Some("1.0.2".into()))] && show(&base.join("v102"), true, &newest) == Home::Current("1.0.2".into()) && show(&base.join("stock"), false, &o) == Home::First,
        format!("{first:?} {after:?}"),
    );

    // --- choices
    // The rows here are the two parts that may be left out: bbb, ccc.
    let ticks = |on: &[bool]| Ticks { on: on.to_vec(), board: vec![None; on.len()], files: None };
    let id = |l: &List, t: &Ticks| l.parts.iter().zip(l.wanted(t, true)).filter(|(_, on)| *on).map(|(p, _)| p.id.clone()).collect::<Vec<_>>().join(" ");
    let none = OnCalc::default();
    check("cg100+: first ticks: needed parts and the defaults", id(&l1, &picks(&l1, &none, true, 9_000_000)) == "core aaa bbb", String::new());
    check("cg100+: a default that doesn't fit isn't ticked", id(&l1, &picks(&l1, &none, true, 1_050_000)) == "core aaa", String::new());
    check("cg100+: a part something ticked needs goes along; without it, it goes", id(&l1, &ticks(&[false, true])) == "core aaa bbb ccc" && id(&l1, &ticks(&[false, false])) == "core aaa", id(&l1, &ticks(&[false, true])));

    // --- put a version on: fresh, the update, a part less, the same again
    let run = |root: &Path, free: u64, l: &List, t: Option<Ticks>, stop: usize| -> (Result<(), apps::Fail>, usize) {
        let k = look(root, true);
        let t = t.unwrap_or_else(|| picks(l, &k.plus, true, free + takes_now(l, &k.plus)));
        let p = plan(l, &t, &k.plus, true, false);
        let data = gather(&cache, &p).expect("all files are here");
        let mut n = 0;
        let r = put(root, free, &p, &data, &mut || { n += 1; if n > stop { Err(io::Error::other("cable out")) } else { Ok(()) } }, &mut |_, _| {});
        let r = r.and_then(|_| finish(root, &p, &mut |_, _| {}).map_err(apps::Fail::Io));
        (r, n)
    };
    let holds = |root: &Path, b: &Files, want: &[usize]| (0..4).all(|i| fs::read(root.join(b[i].0)).ok() == want.contains(&i).then(|| b[i].1.clone()));
    let tmp = |root: &Path| fs::read_dir(root).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("CGNEW"));
    let root = drive("life", mine);
    let r = run(&root, 9_000_000, &l1, None, usize::MAX);
    check("cg100+: first install: core, needed, default parts and the menu land", r.0.is_ok() && holds(&root, &b1, &[0, 1, 2]) && fs::read(root.join("mpm.bin")).unwrap() == b1[4].1 && show(&root, true, &l1) == Home::Current("2.0.0".into()) && safe(&root) && !tmp(&root), format!("{r:?}"));
    let r = run(&root, 9_000_000, &l1, Some(ticks(&[false, false])), usize::MAX);
    check("cg100+: unticking a part removes its file and nothing else", r.0.is_ok() && holds(&root, &b1, &[0, 1]) && safe(&root) && show(&root, true, &l1) == Home::Current("2.0.0".into()), format!("{r:?}"));
    check("cg100+: 2.0.0 -> 2.1.0 is offered", show(&root, true, &l2) == Home::Update(Some("2.0.0".into())), String::new());
    let r = run(&root, 9_000_000, &l2, None, usize::MAX);
    check("cg100+: an update keeps the choice (a default part left out stays out)", r.0.is_ok() && holds(&root, &b2, &[0, 1]) && safe(&root), format!("{r:?}"));
    // eActivity's part file looks like one of CG100+'s: no update, choice or repair may touch it, even if a record names it.
    {
        let part = b2[3].1.clone();
        let root = drive("eact2", &[mine, &[("CGEACT.CGP", &part), ("CGOLD.CGP", &b1[3].1)]].concat());
        let there = |root: &Path| fs::read(root.join("CGEACT.CGP")).ok().as_ref() == Some(&part) && safe(root);
        let mut ok = vec![];
        for (l, t) in [(&l1, Some(ticks(&[true, true]))), (&l2, None), (&l2, Some(ticks(&[false, false])))] {
            let mut on = look(&root, true).plus;
            let mut r = on.record.take().unwrap_or_default();
            r.files.push("CGEACT.CGP".into());
            on.record = Some(r);
            let t2 = t.clone().unwrap_or_else(|| picks(l, &on, true, 9_000_000));
            ok.push(!plan(l, &t2, &on, true, false).remove.iter().any(|n| n.eq_ignore_ascii_case("cgeact.cgp")));
            ok.push(run(&root, 9_000_000, l, t, usize::MAX).0.is_ok() && there(&root));
        }
        check("cg100+: an update, a choice or a repair never removes eActivity's CGEACT.CGP; CG100+'s own old part goes", ok.iter().all(|o| *o) && !root.join("CGOLD.CGP").exists() && holds(&root, &b2, &[0, 1]), format!("{ok:?}"));
    }
    // Part files with a dot in front (CG100+ hides them that way), over the same parts without one, and back.
    {
        let dot = |b: Files| -> Files { b.into_iter().map(|(n, d)| (if n.ends_with(".CGP") { &*Box::leak(format!(".{n}").into_boxed_str()) } else { n }, d)).collect() };
        let (b3, b4) = (dot(build("0000cccc", 9000)), build("0000dddd", 12_000));
        for (_, d) in b3.iter().chain(&b4) {
            fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
        }
        let l3 = parse_list(&text("2.2.0", "0000cccc", &b3, ""));
        check("cg100+: a list whose part files start with a dot is read", l3.is_ok(), format!("{:?}", l3.as_ref().err()));
        if let (Ok(l3), Ok(l4)) = (l3, parse_list(&text("2.3.0", "0000dddd", &b4, ""))) {
            let gone = |root: &Path, b: &Files| (1..4).all(|i| !root.join(b[i].0).exists());
            let on = |root: &Path| run(root, 9_000_000, &l1, None, usize::MAX).0.expect("2.0.0 goes on");
            // Another part of eActivity's, and dotted files nobody knows: never touched, and no reason for a repair.
            let (eact, odd) = (b2[3].1.clone(), b2[2].1.clone());
            let strangers: [(&str, &[u8]); 4] = [("CGEACT.CGP", &eact), (".CGEACT.CGP", &eact), (".CGMINE.CGP", &odd), (".CGMINE.TXT", b"mine")];
            let kept = |root: &Path| strangers.iter().all(|(n, d)| fs::read(root.join(n)).ok().as_deref() == Some(*d));
            let root = drive("dots", &[mine, &strangers].concat());
            on(&root);
            let r = run(&root, 9_000_000, &l3, None, usize::MAX);
            check("cg100+: parts under dotted names replace the ones without", r.0.is_ok() && holds(&root, &b3, &[0, 1, 2]) && gone(&root, &b1) && show(&root, true, &l3) == Home::Current("2.2.0".into()) && safe(&root), format!("{r:?} {:?}", show(&root, true, &l3)));
            check("cg100+: eActivity's part under either name and unknown dotted files stay", kept(&root), String::new());
            let r = run(&root, 9_000_000, &l4, None, usize::MAX);
            check("cg100+: a later list without the dots works too: the dotted parts go", r.0.is_ok() && holds(&root, &b4, &[0, 1, 2]) && gone(&root, &b3) && kept(&root) && show(&root, true, &l4) == Home::Current("2.3.0".into()), format!("{r:?}"));

            // Put on by hand (no record): the parts on the drive are the choice, under either name.
            let hand: Vec<(&str, &[u8])> = [0usize, 1, 3, 4].iter().map(|i| (b1[*i].0, b1[*i].1.as_slice())).collect();
            let k = look(&drive("dots-hand", &hand), true);
            check("cg100+: a part there without the dot counts as chosen for a dotted list", id(&l3, &picks(&l3, &k.plus, true, 9_000_000)) == id(&l1, &picks(&l1, &k.plus, true, 9_000_000)) && new_rows(&l3, &k.plus, true) == new_rows(&l1, &k.plus, true), id(&l3, &picks(&l3, &k.plus, true, 9_000_000)));

            // A dotted part no list has any more: gone when the record says this app put it there, else left alone.
            // The names come from the list and the record only, so a new part needs no change here.
            let mut b5 = dot(build("0000eeee", 15_000));
            b5[3].0 = ".CGDDD.CGP";
            for (_, d) in &b5 {
                fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
            }
            let l5 = parse_list(&text("2.4.0", "0000eeee", &b5, "")).expect("list 5");
            let every = Some(ticks(&[true, true]));
            for (what, stop) in [("", usize::MAX), (", also after a cut-off update", 1)] {
                let root = drive("dots-gone", &[mine, &strangers].concat());
                let _ = fs::remove_file(root.join("CGPLUS.INF"));
                let first = run(&root, 9_000_000, &l3, every.clone(), usize::MAX).0.is_ok() && root.join(".CGCCC.CGP").exists();
                let cut = run(&root, 9_000_000, &l5, every.clone(), stop).0.is_err() == (stop == 1);
                let r = run(&root, 9_000_000, &l5, every.clone(), usize::MAX);
                check(&format!("cg100+: a dotted part the new list hasn't got goes{what}, files nobody put there stay"), first && cut && r.0.is_ok() && !root.join(".CGCCC.CGP").exists() && holds(&root, &b5, &[0, 1, 2, 3]) && kept(&root) && show(&root, true, &l5) == Home::Current("2.4.0".into()), format!("{first} {cut} {r:?}"));
            }

            // The Vietnamese pages were an add-in of their own for a while: a CG100+ that has them takes our add-in away.
            {
                let addin = |name: &[u8], ours: bool| -> Vec<u8> {
                    let mut d = core("0000ffff", 40_000);
                    d[0x40..0x50].fill(0);
                    d[0x40..0x40 + name.len()].copy_from_slice(name);
                    if ours {
                        d[0x7100..0x7108].copy_from_slice(b"CGBUILD:");
                    }
                    d
                };
                let mut b6 = dot(build("0000abcd", 18_000));
                b6[3].0 = ".CGVN.CGP";
                for (_, d) in &b6 {
                    fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
                }
                let l6 = parse_list(&text("2.5.0", "0000abcd", &b6, "")).expect("list 6");
                let (ours, other, physics) = (addin(b"Science", true), addin(b"Science", false), addin(b"Physics", true));
                let left = |l: &List, a: &[u8], b: &[u8]| {
                    let root = drive("sci-app", &[mine, &[("Science.g3a", a), (".CGVNSCI.g3a", b)]].concat());
                    let ok = run(&root, 9_000_000, l, every.clone(), usize::MAX).0.is_ok() && safe(&root) && matches!(show(&root, true, l), Home::Current(_));
                    (ok, root.join("Science.g3a").exists(), root.join(".CGVNSCI.g3a").exists())
                };
                let got = [left(&l6, &ours, &ours), left(&l6, &other, &physics), left(&l3, &ours, &ours)];
                check("cg100+: our Science add-in goes when CG100+ brings its pages; another add-in of that name stays, and a CG100+ without them leaves it", got == [(true, false, false), (true, true, true), (true, true, true)], format!("{got:?}"));
            }

            // Prob Sim had a part of its own for some days; the CG100+ with Casio's apps in a part has it in there. Nothing knows a
            // copy somebody put on by hand.
            {
                let mut b7 = dot(build("0000abce", 18_000));
                b7[1].0 = ".CGCASIO.CGP";
                for (_, d) in &b7 {
                    fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
                }
                let l7 = parse_list(&text("2.6.0", "0000abce", &b7, "")).expect("list 7");
                let old = part("0000aaaa", 9_000, 3);
                let left = |l: &List, prob: &[u8]| {
                    let root = drive("prob", &[mine, &[(".CGPROB.CGP", prob)]].concat());
                    let ok = run(&root, 9_000_000, l, every.clone(), usize::MAX).0.is_ok() && safe(&root) && matches!(show(&root, true, l), Home::Current(_));
                    (ok, root.join(".CGPROB.CGP").exists())
                };
                let got = [left(&l7, &old), left(&l7, b"not a part"), left(&l3, &old)];
                check("cg100+: the old Prob Sim part goes when Casio's apps are a part; no other file of that name, and not with a CG100+ from before", got == [(true, false), (true, true), (true, true)], format!("{got:?}"));
            }

            // The old copies are there until the new ones were read back.
            let root = drive("dots-bad", mine);
            on(&root);
            let k = look(&root, true).plus;
            let p = plan(&l3, &picks(&l3, &k, true, 9_000_000), &k, true, false);
            let r = put(&root, 9_000_000, &p, &gather(&cache, &p).unwrap(), &mut || Ok(()), &mut |_, _| {});
            let whole = (1..3).all(|i| fs::read(root.join(b1[i].0)).ok().as_ref() == Some(&b1[i].1));
            fs::write(root.join(b3[1].0), b"went wrong").unwrap();
            let f = finish(&root, &p, &mut |_, _| {});
            let still = (1..3).all(|i| fs::read(root.join(b1[i].0)).ok().as_ref() == Some(&b1[i].1));
            let h = show(&root, true, &l3);
            let r2 = run(&root, 9_000_000, &l3, None, usize::MAX);
            check("cg100+: with room, the parts without the dot go only after every new file was read back", r.is_ok() && whole && f.is_err() && still && h == Home::Mend { cut: true } && r2.0.is_ok() && gone(&root, &b1) && holds(&root, &b3, &[0, 1, 2]), format!("{whole} {f:?} {still} {h:?} {r2:?}"));

            for (what, free) in [("room for both", 9_000_000u64), ("only just enough", 40_000)] {
                let (mut at, mut bad) = (0, vec![]);
                loop {
                    let _ = fs::remove_dir_all(base.join("dots-pull"));
                    let root = drive("dots-pull", mine);
                    on(&root);
                    if run(&root, free, &l3, None, at).0.is_ok() {
                        break;
                    }
                    let core = fs::read(root.join("CGOS.g3a")).unwrap_or_default();
                    let parts = |b: &Files| (1..3).all(|i| fs::read(root.join(b[i].0)).ok().as_ref() == Some(&b[i].1));
                    let starts = (core == b1[0].1 && parts(&b1)) || (core == b3[0].1 && parts(&b3));
                    let h = show(&root, true, &l3);
                    let fine = h == Home::Mend { cut: true } || (at == 0 && h == Home::Update(Some("2.0.0".into())));
                    let r = run(&root, 9_000_000, &l3, None, usize::MAX);
                    if !fine || !safe(&root) || (free > 700_000 && !starts) || r.0.is_err() || tmp(&root) || !holds(&root, &b3, &[0, 1, 2]) || !gone(&root, &b1) {
                        bad.push(format!("step {at}: {h:?}, whole {starts}, {r:?}"));
                    }
                    at += 1;
                }
                check(&format!("cg100+: to dotted names, cable out at each step, {what}: one press repairs"), at > 5 && bad.is_empty(), format!("{at} places {bad:?}"));
            }
        }
    }
    check("cg100+: a loader this app doesn't know is left alone", fs::read(root.join("mpm.bin")).unwrap() == b1[4].1, String::new());
    let mut l2r = l2.clone();
    l2r.replaces.push(own_loader.clone());
    let r = run(&root, 9_000_000, &l2r, None, usize::MAX);
    check("cg100+: a loader the list replaces is updated, the old one kept as .bak", r.0.is_ok() && fs::read(root.join("mpm.bin")).unwrap() == b2[4].1 && fs::read(root.join("mpm.bin.bak")).unwrap() == b1[4].1, format!("{r:?}"));
    check("cg100+: a later version than the list's: up to date, no going back", show(&root, true, &l1) == Home::Current("2.1.0".into()), format!("{:?}", show(&root, true, &l1)));
    let k = look(&root, true);
    check("cg100+: nothing to change, nothing asked", !changes(&plan(&l2r, &picks(&l2r, &k.plus, true, 0), &k.plus, true, false), &k.plus), String::new());

    // --- no space
    let root = drive("tight", &[mine, &[("mpm.bin", mpm), ("CGOS.g3a", &old_core)]].concat());
    let before = files_in(&root);
    let r = run(&root, 500_000, &l1, None, usize::MAX);
    check("cg100+: no space: refused, nothing on the drive changed", matches!(r.0, Err(apps::Fail::NoSpace { .. })) && files_in(&root) == before, format!("{:?}", r.0));

    // --- a core much bigger than the new one, and new parts that need its room (Windows logs, 26 Dec: "not enough space")
    {
        let old_big = [old_core.clone(), vec![0x33; 2_400_000]].concat();
        let root = drive("swap", &[mine, &[("mpm.bin", mpm), ("CGOS.g3a", &old_big)]].concat());
        let used = |root: &Path| fs::read_dir(root).unwrap().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len().div_ceil(4096) * 4096).sum::<u64>();
        let free = 100_000u64;
        let size = used(&root) + free;
        let k = look(&root, true);
        let p = plan(&l1, &picks(&l1, &k.plus, true, free + takes_now(&l1, &k.plus)), &k.plus, true, false);
        let data = gather(&cache, &p).expect("all files are here");
        let mut most = 0;
        let r = put(&root, free, &p, &data, &mut || { most = most.max(used(&root)); Ok(()) }, &mut |_, _| {});
        let r = r.and_then(|_| finish(&root, &p, &mut |_, _| {}).map_err(apps::Fail::Io));
        most = most.max(used(&root));
        check("cg100+: a big old version's room is used for the new parts, the drive never overflows", r.is_ok() && most <= size && holds(&root, &b1, &[0, 1, 2]) && !tmp(&root) && show(&root, true, &l1) == Home::Current("2.0.0".into()) && safe(&root), format!("{r:?}, {most} of {size}"));
    }

    let seen = |m: &str| { keep_model(&base, m); last_is_875(&base) };
    check("cg100+: the model met last is remembered: an 875, then an 876", !last_is_875(&base) && seen("875") && !seen("876") , String::new());

    // --- the cable comes out at every single step, with much room, some, and only just enough
    for (what, free) in [("room for both", 9_000_000u64), ("room for one file at a time", 750_000), ("only just enough", 40_000)] {
        let (mut cuts, mut bad, mut old_whole, mut at) = (0, vec![], 0, 0);
        loop {
            let root = drive("pull", &[]);
            let _ = fs::remove_dir_all(&root);
            let root = drive("pull", mine);
            run(&root, 9_000_000, &l1, None, usize::MAX).0.expect("2.0.0 goes on");
            let (r, _) = run(&root, free, &l2, None, at);
            if r.is_ok() {
                break;
            }
            cuts += 1;
            let g = fs::read(root.join("CGOS.g3a")).unwrap_or_default();
            let starts = g == b1[0].1 || g == b2[0].1;
            old_whole += starts as usize;
            let h = show(&root, true, &l2);
            // Before the first change it is simply the old version; after it, the repair screen, always.
            let fine = h == Home::Mend { cut: true } || (at == 0 && h == Home::Update(Some("2.0.0".into())));
            if !fine || !safe(&root) || (free > 700_000 && !starts) {
                bad.push(format!("step {at}: {h:?}, starts {starts}"));
            }
            let (r, _) = run(&root, 9_000_000, &l2, None, usize::MAX);
            if r.is_err() || !holds(&root, &b2, &[0, 1, 2]) || tmp(&root) || show(&root, true, &l2) != Home::Current("2.1.0".into()) || !safe(&root) {
                bad.push(format!("step {at}: the repair left {:?}", show(&root, true, &l2)));
            }
            at += 1;
        }
        check(&format!("cg100+: cable out at each step, {what}: message, then one press repairs"), cuts > 5 && bad.is_empty(), format!("{cuts} places, CG100+ still starts after {old_whole} {bad:?}"));
    }
    let r = Record { version: "2.0.0".into(), writing: false, core: sha.clone(), parts: vec![("a".into(), true), ("b".into(), false)], subjects: vec![("maths".into(), Some("edexcel".into())), ("physics".into(), Some(String::new())), ("biology".into(), None)], tell: false, files: vec!["CGOS.g3a".into()], own: vec![("cgx".into(), true), ("cgy".into(), false)] };
    check("cg100+: the record reads back; one cut short asks for a repair", Record::parse(&r.text()) == r && Record::parse(&r.text()[..20]).writing && Record::parse("").writing && Record::parse(&r.text().replace("CGOS.g3a", "CG100P.CFG")).files.is_empty(), String::new());
    let _ = fs::remove_dir_all(&base);
}

/// "What do you study?" (src/cgplus.rs): a list with subjects, as PARTS-FORMAT.md has them, and one more in a later version.
fn subject_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::cgplus::*;
    use crate::device::Usb;
    use crate::layout::{BIG_BYTES, STOCK_BYTES};
    use std::fs;
    use std::io;
    use std::path::Path;

    let base = std::env::temp_dir().join(format!("cu-selftest-subj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let cache = base.join("cache");
    fs::create_dir_all(&cache).unwrap();
    let core = |set: &str| -> Vec<u8> {
        let mut d = vec![0x5Au8; 600_000];
        d[..8].copy_from_slice(&[0xaa, 0xac, 0xbd, 0xaf, 0x90, 0x88, 0x9a, 0x8d]);
        d[0x10..0x14].copy_from_slice(&(!600_000u32).to_be_bytes());
        d[0x7000..0x700e].copy_from_slice(format!("CGSET:{set}").as_bytes());
        d
    };
    let cgp = |mark: &str, n: usize, fill: u8| -> Vec<u8> {
        let mut d = vec![fill; n];
        d[..8].copy_from_slice(b"CGPARTS\x01");
        d[8..12].copy_from_slice(&(n as u32).to_be_bytes());
        d[0x10..0x18].copy_from_slice(mark.as_bytes());
        d
    };
    // (file, title, size, needed, on, needs, subject, boards, storage)
    type P = (&'static str, &'static str, usize, bool, bool, &'static str, &'static str, &'static str, bool);
    const PARTS: [P; 11] = [
        ("CGPYTHON.CGP", "Python", 200_000, false, true, "", "", "", false),
        ("CGMATHS.CGP", "A-level Maths", 800_000, true, true, "", "maths", "\"aqa\",\"edexcel\"", false),
        ("CGFURTH.CGP", "Further Maths", 400_000, false, true, "\"cgmaths\"", "further", "\"aqa\",\"edexcel\",\"ocr\",\"mei\",\"all\"", false),
        ("CGPHYS.CGP", "Physics", 70_000, false, true, "", "physics", "\"aqa\"", false),
        ("CGCS.CGP", "Computer Science", 90_000, false, true, "", "computing", "\"aqa\"", false),
        ("CGDISC.CGP", "Discrete", 90_000, false, true, "\"cgcs\"", "further", "\"aqa\",\"all\"", false),
        ("CGAPPS.CGP", "Geometry, Financial", 120_000, false, true, "", "", "", false),
        ("CGGIAC.CGP", "giac", 3_000_000, false, true, "\"cgmaths\"", "", "", true),
        ("CGPROB.CGP", "Prob Sim", 16_000, false, true, "", "", "", false),
        ("CGLANGVI.CGP", "CG100+ in Vietnamese", 620_000, false, false, "", "", "", false),
        ("CGGEO.CGP", "Geography", 60_000, false, true, "", "geography", "\"aqa\"", false),
    ];
    // geo: with the later subject.
    let make = |ver: &str, set: &str, fill: u8, geo: bool| -> (String, Vec<(&'static str, Vec<u8>)>) {
        let loader = vec![7u8; 14_000];
        let mut files = vec![("mpm.bin", loader), ("CGOS.g3a", core(set))];
        let entry = |n: &str, d: &[u8], mark: &str, big: bool| {
            format!(r#"{{"name":"{n}","size":{},"sha256":"{}","build":"{mark}","url":"https://example.org/{n}"{}}}"#, d.len(), payload::sha256_hex(d), if big { r#","storage":"big""# } else { "" })
        };
        let mut parts = vec![format!(r#"{{"id":"cgos","title":"CG100+","about":"","needed":true,"on":true,"files":[{}]}}"#, entry("CGOS.g3a", &files[1].1, set, false))];
        for (i, p) in PARTS.iter().enumerate().filter(|(i, _)| geo || PARTS[*i].0 != "CGGEO.CGP") {
            let mark = if p.8 { "GIACRUN1" } else { set };
            let d = cgp(mark, p.2, if p.8 { 99 } else { fill + i as u8 });
            let subject = if p.6.is_empty() { String::new() } else { format!(r#""subject":"{}","level":"A-level","boards":[{}],"#, p.6, p.7) };
            let id = p.0[..p.0.len() - 4].to_ascii_lowercase();
            parts.push(format!(r#"{{"id":"{id}","title":"{}","about":"","needed":{},"on":{},"needs":[{}],{subject}"files":[{}]}}"#, p.1, p.3, p.4, p.5, entry(p.0, &d, mark, p.8)));
            files.push((p.0, d));
        }
        let t = format!(r#"{{"format":1,"version":"{ver}","date":"2026-12-25","news":["a","b"],"loader":{},"parts":[{}]}}"#, entry("mpm.bin", &files[0].1, "", false), parts.join(","));
        (t, files)
    };
    let ((t1, f1), (t2, f2)) = (make("2.0.0", "0000aaaa", 1, false), make("2.1.0", "0000bbbb", 30, true));
    let (l1, l2) = (parse_list(&t1).expect("list 1"), parse_list(&t2).expect("list 2"));
    for (_, d) in f1.iter().chain(&f2) {
        fs::write(cache.join(payload::sha256_hex(d)), d).unwrap();
    }
    let names = |l: &List| l.rows().iter().map(|r| r.id.clone()).collect::<Vec<_>>().join(" ");
    check("subjects: one row for each, with all its parts; then what is no subject", names(&l1) == "maths further physics computing cgpython cgapps cggiac cgprob cglangvi" && l1.rows()[1].parts.len() == 2 && l1.rows()[0].always && !l1.rows()[1].always, names(&l1));
    check("subjects: a later version's subject needs no new app", names(&l2).contains("computing geography"), names(&l2));
    let bad = [t1.replacen("\"subject\":\"maths\"", "\"subject\":\"Maths = x\"", 1), t1.replacen("\"edexcel\"", "\"ed excel\"", 1)];
    check("subjects: a name that can't go in CGSUBJ.TXT is refused", bad.iter().all(|t| matches!(parse_list(t), Err(Bad::Damaged(_)))), String::new());

    // "id" or "id=board" for each tick.
    let show = |l: &List, t: &Ticks| l.rows().iter().enumerate().filter(|(i, _)| t.on[*i]).map(|(i, r)| if r.boards.len() > 1 { format!("{}={}", r.id, t.board[i].map_or("?", |b| r.boards[b].as_str())) } else { r.id.clone() }).collect::<Vec<_>>().join(" ");
    let set = |l: &List, t: &mut Ticks, id: &str, on: bool, board: Option<usize>| {
        let i = l.rows().iter().position(|r| r.id == id).expect("a row");
        t.on[i] = on;
        if board.is_some() {
            t.board[i] = board;
        }
    };
    let none = OnCalc::default();
    let t = picks(&l1, &none, true, 14_000_000);
    check("subjects: pressing on gives A-level Maths with AQA, and the rest that is no subject", show(&l1, &t) == "maths=aqa cgpython cgapps cggiac cgprob", show(&l1, &t));
    let t = picks(&l1, &none, false, 4_600_000);
    check("subjects: on 4.7 MB nothing for 15 MB is ticked", show(&l1, &t) == "maths=aqa cgpython cgapps cgprob", show(&l1, &t));
    let t = picks(&l1, &none, false, 1_640_000);
    check("subjects: what doesn't fit isn't ticked by itself", show(&l1, &t) == "maths=aqa cgpython cgprob", format!("{} takes {}", show(&l1, &t), l1.takes(&t, false)));
    let mut t = picks(&l1, &none, true, 14_000_000);
    set(&l1, &mut t, "maths", true, Some(1));
    set(&l1, &mut t, "further", true, Some(4));
    set(&l1, &mut t, "physics", true, None);
    check("subjects: CGSUBJ.TXT as PARTS-FORMAT.md has it", l1.answers(&t).as_deref() == Some("CG100+ subjects 1\r\nmaths=edexcel\r\nfurther=all\r\nphysics\r\n"), format!("{:?}", l1.answers(&t)));
    let w = |t: &Ticks| l1.parts.iter().zip(l1.wanted(t, true)).filter(|x| x.1).map(|x| x.0.id.clone()).collect::<Vec<_>>().join(" ");
    check("subjects: Further Maths brings the file its Discrete needs, and Computer Science stays unticked", w(&t).contains("cgcs") && !show(&l1, &t).contains("computing"), w(&t));
    let c = l2.carry(&l1, &t, picks(&l2, &none, true, 14_000_000));
    check("subjects: another list in between keeps the answers", show(&l2, &c) == show(&l1, &t), show(&l2, &c));

    // --- every file with a tick of its own. "must": only the core and Python can't be left out.
    let lm = parse_list(&t1.replace(r#""needed":true"#, r#""must":false,"needed":true"#).replacen(r#""must":false"#, r#""must":true"#, 1).replacen(r#""id":"cgpython""#, r#""must":true,"id":"cgpython""#, 1)).expect("a list with must");
    let at = |l: &List, id: &str| l.parts.iter().position(|p| p.id == id).expect("a part");
    let wm = |t: &Ticks| lm.parts.iter().zip(lm.wanted(t, true)).filter(|x| x.1).map(|x| x.0.id.clone()).collect::<Vec<_>>().join(" ");
    check("files: an older list's needed parts can't be left out", l1.parts[at(&l1, "cgmaths")].must && !lm.parts[at(&lm, "cgmaths")].must, String::new());
    let mut a = picks(&lm, &none, true, 14_000_000);
    lm.set_all(&mut a, true, true);
    check("files: all of them", wm(&a).split(' ').count() == lm.parts.len() && a.on.iter().all(|x| *x), wm(&a));
    let mut s = a.clone();
    lm.set_all(&mut s, true, false);
    check("files: all of them on 4.7 MB leaves out what is for 15 MB", !lm.wanted(&s, false)[at(&lm, "cggiac")] && lm.wanted(&s, false)[at(&lm, "cglangvi")], String::new());
    let mut b = a.clone();
    lm.set_all(&mut b, false, true);
    check("files: none leaves what CG100+ can't do without, and no subject", wm(&b) == "cgos cgpython" && lm.answers(&b).is_none(), wm(&b));
    lm.set_file(&mut b, at(&lm, "cgpython"), false, true);
    check("files: what can't be left out stays", wm(&b) == "cgos cgpython", wm(&b));
    lm.set_file(&mut b, at(&lm, "cgdisc"), true, true);
    check("files: a file brings the one it needs, whose subject stays unticked", wm(&b) == "cgos cgpython cgcs cgdisc" && show(&lm, &b) == "further=aqa cgpython", format!("{} / {}", wm(&b), show(&lm, &b)));
    lm.set_file(&mut b, at(&lm, "cgcs"), false, true);
    check("files: without a file goes what needs it, and the subject with its last file", wm(&b) == "cgos cgpython" && show(&lm, &b) == "cgpython", format!("{} / {}", wm(&b), show(&lm, &b)));
    lm.set_file(&mut b, at(&lm, "cgphys"), true, true);
    lm.set_file(&mut b, at(&lm, "cgapps"), true, true);
    check("files: a subject's file ticks the subject", show(&lm, &b) == "physics cgpython cgapps", show(&lm, &b));
    let row = |l: &List, id: &str| l.rows().iter().position(|r| r.id == id).expect("a row");
    let mut c = b.clone();
    lm.set_row(&mut c, row(&lm, "further"), true, true);
    check("files: a subject ticked afterwards brings its files", wm(&c) == "cgos cgpython cgmaths cgfurth cgphys cgcs cgdisc cgapps", wm(&c));
    lm.set_row(&mut c, row(&lm, "physics"), false, true);
    check("files: a subject unticked afterwards takes its files along", !wm(&c).contains("cgphys") && wm(&c).contains("cgfurth"), wm(&c));
    let c2 = l2.carry(&lm, &b, picks(&l2, &none, true, 14_000_000));
    let w2 = l2.wanted(&c2, true);
    check("files: another list in between keeps them, and a new subject isn't ticked by itself", w2[at(&l2, "cgphys")] && !w2[at(&l2, "cgfurth")] && !w2[at(&l2, "cggiac")] && !w2[at(&l2, "cggeo")], show(&l2, &c2));

    // --- on a drive
    let own = f1[0].1.as_slice();
    let mine: &[(&str, &[u8])] = &[("CG100P.CFG", b"settings"), ("CG100P.VAR", b"variables"), ("NOTES.TXT", b"mine"), ("CGMINE.TXT", b"mine too")];
    let safe = |root: &Path| mine.iter().all(|(n, d)| fs::read(root.join(n)).ok().as_deref() == Some(*d));
    let drive = |n: &str, files: &[(&str, &[u8])]| {
        let p = base.join(n);
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        for (n, d) in files {
            fs::write(p.join(n), d).unwrap();
        }
        p
    };
    let look = |root: &Path| apps::look_sized(root, 14_000_000, BIG_BYTES);
    let state = |root: &Path, l: &List| home(&Usb::Storage, true, Some(&look(root)), None, l);
    let now = |root: &Path, l: &List| picks(l, &look(root).plus, true, 14_000_000);
    let go = |root: &Path, l: &List, t: &Ticks, tell: bool, free: u64, stop: usize| -> Result<(), apps::Fail> {
        let p = plan(l, t, &look(root).plus, true, tell);
        let data = gather(&cache, &p).expect("all files are here");
        let mut n = 0;
        put(root, free, &p, &data, &mut || { n += 1; if n > stop { Err(io::Error::other("cable out")) } else { Ok(()) } }, &mut |_, _| {})?;
        finish(root, &p, &mut |_, _| {}).map_err(apps::Fail::Io)
    };
    let cgps = |root: &Path| {
        let mut v: Vec<String> = fs::read_dir(root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".CGP")).map(|n| n[2..n.len() - 4].to_string()).collect();
        v.sort();
        v.join(" ")
    };
    let told = |root: &Path| fs::read_to_string(root.join(ANSWERS)).ok();
    let root = drive("life", mine);
    let r = go(&root, &l1, &t, true, 14_000_000, usize::MAX);
    check("subjects: a first install sends what is ticked and the answers", r.is_ok() && cgps(&root) == "APPS CS DISC FURTH GIAC MATHS PHYS PROB PYTHON" && told(&root) == l1.answers(&t) && safe(&root), format!("{r:?} {}", cgps(&root)));
    check("subjects: then it is up to date, giac's own mark and all", state(&root, &l1) == Home::Current("2.0.0".into()), format!("{:?}", state(&root, &l1)));
    // CG100+ reads the answers and deletes them.
    fs::remove_file(root.join(ANSWERS)).unwrap();
    check("subjects: CG100+ took the answers: nothing is missing, and the page shows what was chosen", state(&root, &l1) == Home::Current("2.0.0".into()) && show(&l1, &now(&root, &l1)) == show(&l1, &t) && !asks(&l1, &look(&root).plus, true), show(&l1, &now(&root, &l1)));

    // Physics and Python go.
    let mut t3 = now(&root, &l1);
    set(&l1, &mut t3, "physics", false, None);
    set(&l1, &mut t3, "cgpython", false, None);
    let r = go(&root, &l1, &t3, !l1.same_subjects(&now(&root, &l1), &t3), 14_000_000, usize::MAX);
    check("subjects: unticking takes the files off and tells CG100+; settings and own files stay", r.is_ok() && cgps(&root) == "APPS CS DISC FURTH GIAC MATHS PROB" && told(&root).is_some_and(|s| !s.contains("physics") && s.contains("maths=edexcel")) && safe(&root), format!("{r:?} {}", cgps(&root)));
    fs::remove_file(root.join(ANSWERS)).unwrap();
    let mut t4 = now(&root, &l1);
    set(&l1, &mut t4, "cgpython", true, None);
    let r = go(&root, &l1, &t4, !l1.same_subjects(&now(&root, &l1), &t4), 14_000_000, usize::MAX);
    check("subjects: Python alone tells CG100+ nothing: the list on the calculator stays", r.is_ok() && cgps(&root).contains("PYTHON") && told(&root).is_none() && show(&l1, &now(&root, &l1)).contains("maths=edexcel"), format!("{r:?}"));

    // The update with one more subject.
    let on = look(&root).plus;
    let new: Vec<String> = new_rows(&l2, &on, true).iter().map(|i| l2.rows()[*i].id.clone()).collect();
    let t5 = now(&root, &l2);
    check("subjects: a new one is offered at the update, not ticked", state(&root, &l2) == Home::Update(Some("2.0.0".into())) && asks(&l2, &on, true) && new == ["geography"] && !show(&l2, &t5).contains("geography"), format!("{new:?} {}", show(&l2, &t5)));
    let r = go(&root, &l2, &t5, !l2.same_subjects(&now(&root, &l2), &t5), 14_000_000, usize::MAX);
    check("subjects: an update keeps the choice and leaves the calculator's own list alone", r.is_ok() && cgps(&root) == "APPS CS DISC FURTH GIAC MATHS PROB PYTHON" && told(&root).is_none() && show(&l2, &now(&root, &l2)) == show(&l2, &t5) && safe(&root), format!("{r:?} {}", cgps(&root)));
    check("subjects: and it isn't offered again", !asks(&l2, &look(&root).plus, true), String::new());

    // --- other ways a calculator can come
    let by_hand: Vec<(&str, &[u8])> = f1.iter().filter(|f| !["CGPHYS.CGP", "CGGIAC.CGP"].contains(&f.0)).map(|(n, d)| (*n, d.as_slice())).collect();
    let root = drive("hand", &[mine, &by_hand].concat());
    let h = now(&root, &l1);
    check("subjects: put on by hand: what is there is ticked, no board is guessed, and the page comes once for what is not", show(&l1, &h) == "maths=? further=? computing cgpython cgapps cggiac cgprob cglangvi" && asks(&l1, &look(&root).plus, true) && state(&root, &l1) == Home::Current("2.0.0".into()), show(&l1, &h));
    let r = go(&root, &l2, &now(&root, &l2), false, 14_000_000, usize::MAX);
    check("subjects: updated from there: the boards stay unknown, CG100+ is told nothing", r.is_ok() && told(&root).is_none() && show(&l2, &now(&root, &l2)) == "maths=? further=? computing cgpython cgapps cggiac cgprob cglangvi", show(&l2, &now(&root, &l2)));
    let old_part = cgp("0000aaaa", 5_000, 3);
    let root = drive("sci", &[mine, &by_hand, &[("CGSCI.CGP", old_part.as_slice())]].concat());
    let r = go(&root, &l2, &now(&root, &l2), false, 14_000_000, usize::MAX);
    check("subjects: a part no version has any more goes, a file of the person's that looks like one stays", r.is_ok() && !cgps(&root).contains("SCI") && state(&root, &l2) == Home::Current("2.1.0".into()) && safe(&root), format!("{r:?} {:?}", state(&root, &l2)));
    let mut one = core("00000000");
    one[0x7000..0x700e].fill(0);
    let mut l1k = l1.clone();
    l1k.known.push((payload::sha256_hex(&one), "1.0.2".into()));
    let root = drive("v102", &[mine, &[("mpm.bin", own), ("CGOS.g3a", &one)]].concat());
    check("subjects: from 1.0.2 the question comes once", state(&root, &l1k) == Home::Update(Some("1.0.2".into())) && asks(&l1k, &look(&root).plus, true) && show(&l1k, &now(&root, &l1k)) == "maths=aqa cgpython cgapps cggiac cgprob", String::new());

    // --- chosen file by file
    let root = drive("own", mine);
    let mut e = now(&root, &lm);
    lm.set_all(&mut e, true, true);
    let r = go(&root, &lm, &e, true, 14_000_000, usize::MAX);
    check("files: all of them go on", r.is_ok() && cgps(&root) == "APPS CS DISC FURTH GIAC LANGVI MATHS PHYS PROB PYTHON", format!("{r:?} {}", cgps(&root)));
    let _ = fs::remove_file(root.join(ANSWERS));
    let mut e = now(&root, &lm);
    for id in ["cgmaths", "cgapps"] {
        lm.set_file(&mut e, at(&lm, id), false, true);
    }
    let r = go(&root, &lm, &e, !lm.same_subjects(&now(&root, &lm), &e), 14_000_000, usize::MAX);
    check("files: what is unticked comes off, with what needs it; nothing else does", r.is_ok() && cgps(&root) == "CS DISC LANGVI PHYS PROB PYTHON" && safe(&root), format!("{r:?} {}", cgps(&root)));
    let _ = fs::remove_file(root.join(ANSWERS));
    check("files: a file left out is no fault, and the page shows the choice again", state(&root, &lm) == Home::Current("2.0.0".into()) && wm(&now(&root, &lm)) == wm(&e) && !changes(&plan(&lm, &now(&root, &lm), &look(&root).plus, true, false), &look(&root).plus), format!("{:?} {}", state(&root, &lm), wm(&now(&root, &lm))));
    let lm2 = parse_list(&t2.replace(r#""needed":true"#, r#""must":false,"needed":true"#).replacen(r#""must":false"#, r#""must":true"#, 1)).expect("a later list with must");
    let mut cuts = 0;
    let mut bad = vec![];
    loop {
        let root = drive("own-pull", mine);
        go(&root, &lm, &e, true, 14_000_000, usize::MAX).expect("goes on");
        let _ = fs::remove_file(root.join(ANSWERS));
        let up = now(&root, &lm2);
        if go(&root, &lm2, &up, false, 14_000_000, cuts).is_ok() {
            check("files: an update keeps the choice, and what's new in it isn't a subject by itself", cgps(&root) == "CS DISC LANGVI PHYS PROB PYTHON" && state(&root, &lm2) == Home::Current("2.1.0".into()) && safe(&root), cgps(&root));
            break;
        }
        if cuts > 0 {
            let r = go(&root, &lm2, &now(&root, &lm2), false, 14_000_000, usize::MAX);
            if r.is_err() || cgps(&root) != "CS DISC LANGVI PHYS PROB PYTHON" || state(&root, &lm2) != Home::Current("2.1.0".into()) {
                bad.push(format!("step {cuts}: {r:?} {}", cgps(&root)));
            }
        }
        cuts += 1;
    }
    check("files: cable out at each step of that update: one press mends it, with the same files", cuts > 5 && bad.is_empty(), format!("{cuts} places {bad:?}"));

    // --- 4.7 MB: what doesn't fit is refused before anything changes
    let stock = apps::look_sized(&drive("small", mine), 1_800_000, STOCK_BYTES);
    let all = Ticks { on: vec![true; l1.rows().len()], board: vec![Some(0); l1.rows().len()], files: None };
    let p = plan(&l1, &all, &stock.plus, false, true);
    check("subjects: 4.7 MB: all of it is counted before copying, without what is for 15 MB", p.more > 1_800_000 && !p.want.iter().any(|f| f.name == "CGGIAC.CGP"), format!("{}", p.more));

    // --- the cable comes out at every step of a copy that brings new answers
    for (what, free) in [("room for both", 14_000_000u64), ("only just enough", 60_000)] {
        let (mut cuts, mut bad) = (0, vec![]);
        loop {
            let root = drive("pull", mine);
            go(&root, &l1, &t, true, 14_000_000, usize::MAX).expect("2.0.0 goes on");
            fs::remove_file(root.join(ANSWERS)).unwrap();
            let mut n = now(&root, &l2);
            set(&l2, &mut n, "maths", true, Some(0));
            set(&l2, &mut n, "physics", false, None);
            if go(&root, &l2, &n, true, free, cuts).is_ok() {
                break;
            }
            if cuts > 0 {
                let s = state(&root, &l2);
                let back = now(&root, &l2);
                let r = go(&root, &l2, &back, false, 14_000_000, usize::MAX);
                if s != (Home::Mend { cut: true }) || show(&l2, &back) != show(&l2, &n) || r.is_err() || told(&root) != l2.answers(&n) || cgps(&root).contains("PHYS") || state(&root, &l2) != Home::Current("2.1.0".into()) || !safe(&root) {
                    bad.push(format!("step {cuts}: {s:?} {r:?} {} {:?}", cgps(&root), told(&root)));
                }
            }
            cuts += 1;
        }
        check(&format!("subjects: cable out at each step, {what}: one press mends it, with the new answers"), cuts > 5 && bad.is_empty(), format!("{cuts} places {bad:?}"));
    }
    let _ = fs::remove_dir_all(&base);
}

fn files_in(d: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<_> = std::fs::read_dir(d).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
    v.sort();
    v
}

/// The app's own update: version compare and latest.json (src/update.rs). No network.
fn selfupdate_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::update::{Json, newer, parse_json, parse_latest, parse_version};
    let cmp = [
        ("0.5.0", "0.4.0", true),
        ("0.4.1", "0.4.0", true),
        ("0.10.0", "0.9.9", true),
        ("1.0", "0.99.99", true),
        ("v0.5.0", "0.4.0", true),
        ("0.4.0", "0.4.0", false),
        ("0.4", "0.4.0", false),
        ("0.4.0.1", "0.4.0", true),
        ("0.3.9", "0.4.0", false),
        ("0.4.0-beta", "0.3.0", false),
        ("", "0.3.0", false),
        ("0..1", "0.0.0", false),
        ("x", "0.0.0", false),
        ("99999999999", "0", false),
    ];
    let bad: Vec<_> = cmp.iter().filter(|(r, l, want)| newer(r, l) != *want).collect();
    check("self-update: version compare (14 cases)", bad.is_empty(), format!("{bad:?}"));
    check(
        "self-update: running version reads as a version",
        parse_version(crate::update::VERSION).is_some(),
        crate::update::VERSION.into(),
    );

    let sum = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let good = format!(
        r#"{{ "version": "0.5.1", "date": "2026-12-01",
  "platforms": {{
    "linux-x86_64":   {{ "url": "https://casio-unlocked.pages.dev/dl/casio-unlocked-linux-x86_64-0.5.1.tar.xz", "sha256": "{sum}", "size": 9756772 }},
    "windows-x86_64": {{ "url": "https://casio-unlocked.pages.dev/dl/casio-unlocked-windows-0.5.1.zip", "sha256": "{}", "size": 9252118 }}
  }}, "notes": "caf\u00e9 \ud83d\udd13 \"q\" \/ é", "extra": [1, -2.5e3, true, false, null, {{}}, []] }}"#,
        sum.to_uppercase()
    );
    let lin = parse_latest(&good, "linux-x86_64");
    check(
        "self-update: latest.json, linux entry",
        lin.as_ref().is_some_and(|l| l.version == "0.5.1"
            && l.url.ends_with("/dl/casio-unlocked-linux-x86_64-0.5.1.tar.xz")
            && l.sha256 == sum
            && l.size == 9_756_772),
        format!("{lin:?}"),
    );
    let win = parse_latest(&good, "windows-x86_64");
    check(
        "self-update: latest.json, windows entry (sha256 lowercased)",
        win.as_ref().is_some_and(|l| l.url.ends_with(".zip") && l.sha256 == sum && l.size == 9_252_118),
        format!("{win:?}"),
    );
    let notes = parse_json(&good).and_then(|j| j.get("notes").cloned());
    check(
        "self-update: JSON strings (escapes, surrogate pair, UTF-8)",
        notes == Some(Json::Str("café 🔓 \"q\" / é".into())),
        format!("{notes:?}"),
    );
    // (nothing is published for a Mac: it is never offered another system's file)
    check("self-update: this build's platform key", parse_latest(&good, crate::update::PLATFORM).is_some() == cfg!(any(target_os = "linux", windows)), crate::update::PLATFORM.into());
    let swap = |a: &str, b: &str| good.replacen(a, b, 1);
    let rejects = [
        ("no entry for the platform", parse_latest(&good, "mac-arm64")),
        ("http url", parse_latest(&swap("https://casio-unlocked.pages.dev/dl/casio-unlocked-linux", "http://x/linux"), "linux-x86_64")),
        ("short sha256", parse_latest(&swap(&format!("\"{sum}\""), "\"abc\""), "linux-x86_64")),
        ("size 0", parse_latest(&swap("9756772", "0"), "linux-x86_64")),
        ("size 1.5", parse_latest(&swap("9756772", "1.5"), "linux-x86_64")),
        ("size as a string", parse_latest(&swap("9756772", "\"9756772\""), "linux-x86_64")),
        ("size 1 GB", parse_latest(&swap("9756772", "1000000000"), "linux-x86_64")),
        ("bad version", parse_latest(&swap("\"0.5.1\"", "\"latest\""), "linux-x86_64")),
        ("trailing comma", parse_latest(&swap("[]] }", "[],] }"), "linux-x86_64")),
        ("cut short", parse_latest(&good[..good.len() - 3], "linux-x86_64")),
        ("text after", parse_latest(&format!("{good} x"), "linux-x86_64")),
        ("raw newline in a string", parse_latest(&swap("2026-12-01", "2026\n12"), "linux-x86_64")),
        ("an HTML error page", parse_latest("<html>Not Found</html>", "linux-x86_64")),
        ("empty", parse_latest("", "linux-x86_64")),
    ];
    let took: Vec<_> = rejects.iter().filter(|(_, r)| r.is_some()).map(|(n, _)| *n).collect();
    check("self-update: latest.json refused when wrong (14 cases)", took.is_empty(), format!("{took:?}"));
    let deep = "[".repeat(100) + &"]".repeat(100);
    check("self-update: deep nesting refused, no stack overflow", parse_json(&deep).is_none(), String::new());
}

/// A small PDF made here (2 pages, a blue box on the first), so the selftest needs no files from outside.
fn tiny_pdf() -> Vec<u8> {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>".to_string(),
        {
            let s = "0 0 1 rg 20 20 60 40 re f";
            format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len())
        },
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 200] /Contents 6 0 R >>".to_string(),
        {
            let s = "1 0 0 rg 0 0 100 20 re f";
            format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len())
        },
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let x = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for a in at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).bytes());
    out
}

/// My files from 1.0.3 (src/myfiles.rs): which form a calculator takes, names it opens, files as they are,
/// only what it can't read converted, the folder plan and the space check.
/// v110files: tables back from the calculator (src/fromcalc.rs): new and changed CSVs copied, nothing written over
/// that the person has, nothing deleted.
fn fromcalc_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::fromcalc::{self, fetch};
    use std::fs;
    let base = std::env::temp_dir().join(format!("cu-selftest-fromcalc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let drive = base.join("drive");
    let pc = base.join("pc").join(fromcalc::DIR);
    let mine = drive.join(crate::myfiles::DIR);
    fs::create_dir_all(&mine).unwrap();
    fs::create_dir_all(drive.join("@MainMem")).unwrap();
    fs::create_dir_all(drive.join("DATA")).unwrap();
    let put = |p: &std::path::Path, d: &str| fs::write(p, d).unwrap();
    put(&mine.join("TABLE.csv"), "\"X\",\"Y1\"\r\n1,1\r\n2,4\r\n");
    put(&mine.join("Revision notes.txt"), "not a table");
    put(&drive.join("FILE1.csv"), "1,2\r\n3,4\r\n");
    put(&drive.join("DATA").join("MAT1.CSV"), "5\r\n");
    put(&drive.join("@MainMem").join("X.csv"), "1\r\n");
    put(&drive.join("CGOS.g3a"), "not a table");
    let read = |p: &str| fs::read_to_string(pc.join(p)).unwrap_or_default();

    let f = fetch(&drive, &pc);
    check(
        "from calc: the CSVs of My files, the root and a folder are copied (My files and the root to the top, a folder into its own); nothing else",
        f.copied == ["DATA/MAT1.CSV", "FILE1.csv", "TABLE.csv"]
            && read("TABLE.csv") == "\"X\",\"Y1\"\r\n1,1\r\n2,4\r\n"
            && read("DATA/MAT1.CSV") == "5\r\n"
            && !pc.join("Revision notes.txt").exists()
            && !pc.join("X.csv").exists()
            && f.failed.is_empty(),
        format!("{f:?}"),
    );
    check(
        "from calc: the window's line names how many and where",
        fromcalc::line(&f).is_some_and(|l| l.starts_with("3 tables saved on the calculator copied to ") && l.contains("My files")),
        format!("{:?}", fromcalc::line(&f)),
    );
    let f = fetch(&drive, &pc);
    check("from calc: again with nothing changed: nothing copied, no line", f.copied.is_empty() && fromcalc::line(&f).is_none(), format!("{f:?}"));

    // A table changed on the calculator: its unchanged copy here is brought up to date.
    put(&mine.join("TABLE.csv"), "\"X\",\"Y1\"\r\n1,1\r\n2,4\r\n3,9\r\n");
    let f = fetch(&drive, &pc);
    check(
        "from calc: a table changed on the calculator replaces this app's own copy, which nobody had changed",
        f.copied == ["TABLE.csv"] && f.beside.is_empty() && read("TABLE.csv").ends_with("3,9\r\n"),
        format!("{f:?}"),
    );

    // The person changed the copy here: never written over; the calculator's newer one goes beside it.
    put(&pc.join("TABLE.csv"), "my own notes");
    put(&mine.join("TABLE.csv"), "\"X\",\"Y1\"\r\n4,16\r\n");
    let f = fetch(&drive, &pc);
    check(
        "from calc: a copy the person changed is kept; the calculator's newer table goes beside it as \"TABLE 2.csv\"",
        read("TABLE.csv") == "my own notes" && f.copied == ["TABLE 2.csv"] && f.beside == ["TABLE 2.csv"] && read("TABLE 2.csv").ends_with("4,16\r\n"),
        format!("{f:?}"),
    );
    put(&mine.join("TABLE.csv"), "\"X\",\"Y1\"\r\n5,25\r\n");
    let f = fetch(&drive, &pc);
    check(
        "from calc: changed again: \"TABLE 2.csv\", this app's own copy, is the one brought up to date (no TABLE 3)",
        f.copied == ["TABLE 2.csv"] && read("TABLE 2.csv").ends_with("5,25\r\n") && read("TABLE.csv") == "my own notes" && !pc.join("TABLE 3.csv").exists(),
        format!("{f:?}"),
    );

    // A file of the person's with the name of a new table: kept, the table beside it.
    put(&pc.join("FILE2.csv"), "theirs");
    put(&drive.join("FILE2.csv"), "7,8\r\n");
    let f = fetch(&drive, &pc);
    check(
        "from calc: a new table whose name a file here has already goes beside it (\"FILE2 2.csv\"); that file is untouched",
        f.copied == ["FILE2 2.csv"] && read("FILE2.csv") == "theirs" && read("FILE2 2.csv") == "7,8\r\n",
        format!("{f:?}"),
    );

    // Deleted here: not brought back until the calculator's table changes.
    fs::remove_file(pc.join("FILE1.csv")).unwrap();
    let f = fetch(&drive, &pc);
    let gone = f.copied.is_empty() && !pc.join("FILE1.csv").exists();
    put(&drive.join("FILE1.csv"), "1,2\r\n3,4\r\n5,6\r\n");
    let f2 = fetch(&drive, &pc);
    check(
        "from calc: a copy deleted here stays deleted; it comes back once the table on the calculator changes",
        gone && f2.copied == ["FILE1.csv"] && read("FILE1.csv").ends_with("5,6\r\n"),
        format!("{f:?} {f2:?}"),
    );

    // Two files, one name here (the root's and My files'): both kept.
    put(&drive.join("TWIN.csv"), "1\r\n");
    put(&mine.join("TWIN.csv"), "2\r\n");
    let f = fetch(&drive, &pc);
    check(
        "from calc: My files' TWIN.csv and the root's TWIN.csv both come, the root's (listed after My files) as \"TWIN 2.csv\"",
        f.copied.len() == 2 && read("TWIN.csv") == "2\r\n" && read("TWIN 2.csv") == "1\r\n",
        format!("{f:?}"),
    );

    // Nothing on the calculator is written or deleted.
    let before: Vec<_> = crate::files::scan(&drive).unwrap().into_iter().map(|e| (e.name, e.size)).collect();
    let _ = fetch(&drive, &pc);
    let after: Vec<_> = crate::files::scan(&drive).unwrap().into_iter().map(|e| (e.name, e.size)).collect();
    check("from calc: the calculator's drive is only read (same files, same sizes)", before == after, format!("{before:?} {after:?}"));

    // No CSV on the calculator: no folder made here.
    let empty = base.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let pc2 = base.join("pc2").join(fromcalc::DIR);
    let f = fetch(&empty, &pc2);
    check("from calc: a calculator with no tables: nothing made on this computer", f.copied.is_empty() && !pc2.exists(), format!("{f:?}"));
    let _ = fs::remove_dir_all(&base);
}

/// The search over the My files list (src/find.rs): names and words, of files to copy and of those on the calculator.
fn find_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::find::{self, Hit, Query};
    use crate::ui::{Wait, shown_line};
    use std::fs;
    use std::sync::atomic::AtomicBool;
    let note = "Newton\u{2019}s second law\nCaf\u{e9} visit\n- Use the **chain rule** here\nThe angle \u{3b8}, x\u{b2}\n";
    let hit = |typed: &str, name: &str, text: Option<&str>| Query::new(typed).hit(name, text);
    check("find: nothing typed, or only spaces: every file is shown", hit("", "a.pdf", None) == Some(Hit::Name) && Query::new("  ").is_empty(), String::new());
    check("find: part of a name, capitals and accents or not", hit("CIRC", "Unit circle.png", None) == Some(Hit::Name) && hit("resume", "R\u{e9}sum\u{e9}.txt", None) == Some(Hit::Name) && hit("re\u{301}sum", "Resume.txt", None) == Some(Hit::Name), String::new());
    check("find: - and _ in a name are spaces", hit("mark scheme", "Mark_scheme-2025.pdf", None) == Some(Hit::Name), String::new());
    check("find: words in a note, with their line", hit("chain rule", "x.txt", Some(note)) == Some(Hit::Line("Use the chain rule here".into())), format!("{:?}", hit("chain rule", "x.txt", Some(note))));
    check("find: several words, any order, over lines and the name", hit("cafe rule", "x.txt", Some(note)).is_some() && hit("rule week3", "Week3.txt", Some(note)).is_some() && hit("rule banana", "x.txt", Some(note)).is_none(), String::new());
    check("find: an apostrophe, theta and squared as they are typed", hit("newtons", "x.txt", Some(note)).is_some() && hit("newton's", "x.txt", Some(note)).is_some() && hit("theta", "x.txt", Some(note)).is_some() && hit("x2", "x.txt", Some(note)).is_some(), String::new());
    check("find: a PDF or picture by its name only", hit("chain", "Scan.pdf", None).is_none(), String::new());
    let long = format!("{} zebra {}", "word ".repeat(60), "more ".repeat(60));
    let l = hit("zebra", "x.txt", Some(&long));
    check("find: a long line is cut round the word", matches!(&l, Some(Hit::Line(s)) if s.contains("zebra") && s.chars().count() <= 80 && s.starts_with('\u{2026}') && s.ends_with('\u{2026}')), format!("{l:?}"));
    let wide = "\u{df}\u{e6}\u{3b8}".repeat(400) + " q\u{301}zebra";
    check("find: no letter breaks the cutting", hit("zebra", "x", Some(&wide)).is_some() && hit("\u{df}\u{e6}", "x", Some(&wide)).is_some() && hit("\u{0}\u{fffd}", "x", Some(&wide)).is_none(), String::new());

    // the calculator's own: read once, text files only, what is damaged or gone left out, stopped when asked
    let base = std::env::temp_dir().join(format!("cu-selftest-find-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let dir = base.join(crate::myfiles::DIR);
    fs::create_dir_all(dir.join("Folder.txt")).unwrap();
    fs::write(dir.join("A.txt"), "one chain").unwrap();
    fs::write(dir.join("B.csv"), b"two,\xff\xfe\x00chain").unwrap();
    fs::write(dir.join("C.png"), "chain").unwrap();
    fs::write(dir.join("D.md"), "x".repeat(70_000) + " chain").unwrap();
    let mut names = crate::myfiles::read_drive(&base);
    names.push(("Gone.txt".into(), 9));
    names.sort();
    let t = find::read_calc(&base, &names, &AtomicBool::new(false));
    check("find: the calculator's texts: notes and tables, no picture, folder or missing file", t.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>() == ["A.txt", "B.csv", "D.md"], format!("{:?}", t.iter().map(|x| &x.0).collect::<Vec<_>>()));
    check("find: ... a damaged one too, and only the 64 KB the calculator shows", t.len() == 3 && hit("two chain", "B.csv", Some(&t[1].1)).is_some() && t[2].1.len() == 65536, String::new());
    check("find: ... none when the drive is wanted for something else", find::read_calc(&base, &names, &AtomicBool::new(true)).is_empty(), String::new());
    let _ = fs::remove_dir_all(&base);

    // hidden is not left out, and the line says so
    for (got, want) in [
        (shown_line(3, 20, 20, 0, 0, Wait::No), "3 of 20 shown, all 20 will be copied."),
        (shown_line(0, 20, 20, 2, 31, Wait::No), "0 of 20 shown, all 20 will be copied. 2 of 31 on the calculator shown."),
        (shown_line(1, 20, 18, 0, 0, Wait::No), "1 of 20 shown. 18 will be copied, shown or not."),
        (shown_line(1, 20, 0, 0, 0, Wait::No), "1 of 20 shown."),
        (shown_line(0, 1, 1, 4, 9, Wait::No), "0 of 1 shown, it will be copied. 4 of 9 on the calculator shown."),
        (shown_line(0, 0, 0, 2, 31, Wait::No), "2 of 31 on the calculator shown."),
        (shown_line(5, 20, 12, 0, 0, Wait::Reading), "5 of 20 shown. The files are still being read."),
        (shown_line(5, 20, 20, 0, 0, Wait::Full), "5 of 20 shown. The space is counted for all of them."),
    ] {
        check("find: the line under the list", got == want, got);
    }
}

fn myfiles_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::cudb::Kind;
    use crate::myfiles::{self, Format, calc_name, calc_reads};
    use image::ImageEncoder;
    use std::fs;
    use std::path::Path;
    let base = std::env::temp_dir().join(format!("cu-selftest-myfiles-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let src = base.join("src");
    fs::create_dir_all(&src).unwrap();
    let put = |n: &str, d: &[u8]| {
        fs::write(src.join(n), d).unwrap();
        src.join(n)
    };
    let conv = |p: &Path| myfiles::convert(p, Format::Folder, |_, _| {});

    // Which CG100+: the marker (cgos/src/cudb.c), v101files' PDF message, an older one, none.
    let cg = crate::payload::get("CGOS.g3a").unwrap();
    check(
        "my files folder: CG100+ with \"CU-MYFILES 1\" or v101files' PDF message reads the folder; one without, \\CUDB\\",
        myfiles::reads_folder(b"..\0CU-MYFILES 1\0..")
            && myfiles::reads_folder(b"x PDFs need converting: add them y")
            && myfiles::format_for(Some(b"an older CG100+")) == Format::Cudb
            && myfiles::format_for(None) == Format::Folder,
        String::new(),
    );

    // Names the calculator opens (lib/files.c valid_long: Latin-1, no \/:*?"<>|, 40 characters).
    let names = [
        calc_name("Photo: board?", "jpg"),
        calc_name("été 2025 — maths", "txt"),
        calc_name("Ελληνικά", "md"),
        calc_name(".hidden", "txt"),
        calc_name(&"a".repeat(60), "csv"),
        calc_name("  ", "txt"),
        calc_name("“Quotes” <1>", "md"),
    ];
    check(
        "my files folder: names (: to -, ? dropped, é kept, Greek to _, no dot first, 40 characters, quotes)",
        names[0] == "Photo- board.jpg"
            && names[1] == "été 2025 - maths.txt"
            && names[2] == "________.md"
            && names[3] == "hidden.txt"
            && names[4] == format!("{}.csv", "a".repeat(36))
            && names[5] == "File.txt"
            && names[6] == "'Quotes' 1.md",
        format!("{names:?}"),
    );

    // Text as it is.
    let note_b = b"# Trig\r\nsin^2 + cos^2 = 1\r\n".to_vec();
    let note = conv(&put("Revision notes.txt", &note_b));
    check(
        "my files folder: a UTF-8 note goes byte for byte (CR LF kept), named as on the computer",
        note.as_ref().is_ok_and(|i| i.data == note_b && i.name == "Revision notes.txt" && i.title == "Revision notes" && i.kind == Kind::Note && i.note.is_none()),
        format!("{note:?}"),
    );
    let w = conv(&put("Shop.txt", b"caf\xe9 \xa35 \x96 ok"));
    check(
        "my files folder: Windows text becomes UTF-8 (é £ –), with a note",
        w.as_ref().is_ok_and(|i| i.data == "café £5 – ok".as_bytes() && i.note.as_deref().is_some_and(|n| n.contains("UTF-8"))),
        format!("{w:?}"),
    );
    let md = conv(&put("Circles.markdown", b"Area: $A=pi*r^2$\n"));
    let plain_md = conv(&put("Plan.md", b"- read\n"));
    let csv_b = b"x,y\n1,2\n3,4\n".to_vec();
    let csv = conv(&put("Results 2025.csv", &csv_b));
    check(
        "my files folder: .md with maths is a formula sheet (.markdown goes as .md), without is a note; .csv as it is",
        md.as_ref().is_ok_and(|i| i.kind == Kind::Sheet && i.name == "Circles.md")
            && plain_md.as_ref().is_ok_and(|i| i.kind == Kind::Note && i.name == "Plan.md")
            && csv.as_ref().is_ok_and(|i| i.kind == Kind::Table && i.data == csv_b),
        format!("{md:?} {plain_md:?}"),
    );
    let bad: Vec<_> = [
        ("bin.txt", b"a\0b".to_vec()),
        ("empty.txt", vec![]),
        ("q.csv", b"a,b\n\"x\ny\",2\n".to_vec()),
        ("song.mp3", b"ID3".to_vec()),
        ("cut.png", {
            let mut o = vec![];
            image::codecs::png::PngEncoder::new(&mut o).write_image(&[9u8; 300 * 3 * 200], 300, 200, image::ExtendedColorType::Rgb8).unwrap();
            o.truncate(o.len() / 2);
            o
        }),
        ("IMG_1.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec()),
    ]
    .iter()
    .map(|(n, d)| (n.to_string(), conv(&put(n, d)).err()))
    .collect();
    check(
        "my files folder: refused with a reason: binary, empty, a quoted line end, .mp3, a damaged PNG, HEIC",
        bad.iter().all(|(_, e)| e.as_ref().is_some_and(|e| !e.is_empty())) && bad[5].1.as_deref().is_some_and(|e| e.contains("HEIC")),
        format!("{bad:?}"),
    );

    // Pictures: as they are when the calculator reads them and they're not far bigger than its screen.
    let enc_png = |w: u32, h: u32| {
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, 90]).collect();
        let mut o = vec![];
        image::codecs::png::PngEncoder::new(&mut o).write_image(&px, w, h, image::ExtendedColorType::Rgb8).unwrap();
        o
    };
    let small_png = enc_png(100, 60);
    let mut small_jpg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut small_jpg, 80).write_image(&[120u8; 200 * 100 * 3], 200, 100, image::ExtendedColorType::Rgb8).unwrap();
    let mut bmp = vec![];
    image::codecs::bmp::BmpEncoder::new(&mut bmp).write_image(&[50u8; 30 * 20 * 3], 30, 20, image::ExtendedColorType::Rgb8).unwrap();
    let p1 = conv(&put("Graph.png", &small_png));
    let p2 = conv(&put("Board.JPEG", &small_jpg));
    let p3 = conv(&put("Sketch.bmp", &bmp));
    let p4 = conv(&put("Mislabelled.jpg", &small_png));
    check(
        "my files folder: a PNG, a JPEG and a BMP it reads go byte for byte; a PNG called .jpg goes as .png",
        p1.as_ref().is_ok_and(|i| i.data == small_png && i.name == "Graph.png" && i.note.is_none())
            && p2.as_ref().is_ok_and(|i| i.data == small_jpg && i.name == "Board.JPEG")
            && p3.as_ref().is_ok_and(|i| i.data == bmp && i.name == "Sketch.bmp")
            && p4.as_ref().is_ok_and(|i| i.data == small_png && i.name == "Mislabelled.png"),
        format!("{:?} {:?} {:?}", p1.as_ref().map(|i| &i.name), p2.as_ref().map(|i| &i.name), p4.as_ref().map(|i| &i.name)),
    );
    check(
        "my files folder: what CG100+ reads (cudb_img.c): baseline JPEG, PNG, BMP yes; progressive, CMYK, interlaced, GIF no",
        calc_reads(&small_png) && calc_reads(&small_jpg) && calc_reads(&bmp)
            && !calc_reads(include_bytes!("testdata/progressive.jpg"))
            && !calc_reads(include_bytes!("testdata/cmyk.jpg"))
            && !calc_reads(include_bytes!("testdata/interlaced.png"))
            && !calc_reads(include_bytes!("testdata/small.gif")),
        String::new(),
    );
    let dims = |d: &[u8]| image::load_from_memory(d).map(|i| (i.width(), i.height())).ok();
    let big = conv(&put("Big diagram.png", &enc_png(2000, 1200)));
    check(
        "my files folder: a 2000 x 1200 PNG is made 720 x 432 (a PNG it reads), with a note",
        big.as_ref().is_ok_and(|i| i.name == "Big diagram.png" && dims(&i.data) == Some((720, 432)) && calc_reads(&i.data) && i.note.as_deref() == Some("made 720 x 432 (it was 2000 x 1200)")),
        format!("{:?}", big.as_ref().map(|i| (&i.name, &i.note))),
    );
    let ph = conv(&put("IMG_2041.jpg", include_bytes!("testdata/exif6.jpg")));
    let upright = ph.as_ref().ok().and_then(|i| image::load_from_memory(&i.data).ok()).map(|im| {
        let im = im.to_rgb8();
        let (t, b) = (im.get_pixel(120, 40), im.get_pixel(120, 390));
        (im.dimensions(), t[0] > 150 && t[2] < 100 && b[2] > 150 && b[0] < 100)
    });
    check(
        "my files folder: a 1800 x 1000 photo with EXIF \"turn 90\" is stood up and made 240 x 432, a baseline JPEG",
        upright == Some(((240, 432), true)) && ph.as_ref().is_ok_and(|i| i.name == "IMG_2041.jpg" && calc_reads(&i.data)),
        format!("{upright:?} {:?}", ph.as_ref().map(|i| &i.note)),
    );
    let fixed: Vec<_> = [
        ("Prog.jpg", &include_bytes!("testdata/progressive.jpg")[..], "Prog.jpg", (64, 48)),
        ("Print.jpg", &include_bytes!("testdata/cmyk.jpg")[..], "Print.jpg", (24, 16)),
        ("Lace.png", &include_bytes!("testdata/interlaced.png")[..], "Lace.png", (40, 30)),
        ("Anim.gif", &include_bytes!("testdata/small.gif")[..], "Anim.png", (30, 20)),
    ]
    .iter()
    .map(|(n, d, want, wh)| {
        let r = conv(&put(n, d));
        (n.to_string(), r.as_ref().is_ok_and(|i| i.name == *want && calc_reads(&i.data) && dims(&i.data) == Some(*wh) && i.note.is_some()))
    })
    .collect();
    check(
        "my files folder: a progressive JPEG, a CMYK JPEG, an interlaced PNG and a GIF become pictures it reads, same size",
        fixed.iter().all(|f| f.1),
        format!("{fixed:?}"),
    );
    let pdf = conv(&put("Mark scheme.pdf", &tiny_pdf()));
    check(
        "my files folder: a PDF becomes \"Mark scheme.cui\", 2 pages it draws",
        pdf.as_ref().is_ok_and(|i| i.name == "Mark scheme.cui" && i.pages == 2 && crate::cudb::decode_page(&i.data, 1).is_ok()),
        format!("{:?}", pdf.as_ref().map(|i| (&i.name, i.pages))),
    );

    // The folder: names kept, nothing written twice, a different file of the same name numbered.
    let items: Vec<_> = [&note, &csv, &p1, &ph, &pdf].iter().map(|r| r.as_ref().unwrap().clone()).collect();
    let drive = base.join("drive");
    fs::create_dir_all(&drive).unwrap();
    let plan = myfiles::plan(&drive, &items).unwrap();
    let need = myfiles::need(&drive, &plan);
    let r = myfiles::install(&drive, need - 1, &items, &mut |_, _| {});
    check("my files folder: one byte short -> refused, nothing written", matches!(r, Err(crate::cudb::Fail::NoSpace { .. })) && !drive.join("My files").exists(), format!("{r:?}"));
    let r = myfiles::install(&drive, need, &items, &mut |_, _| {});
    let listed = |d: &Path| {
        let mut v: Vec<String> = fs::read_dir(d.join("My files")).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    };
    check(
        "my files folder: exactly enough -> 5 files in \"My files\" under their own names, read back, no index",
        r == Ok(5)
            && listed(&drive) == ["IMG_2041.jpg", "Mark scheme.cui", "Results 2025.csv", "Revision notes.txt", "Graph.png"].iter().map(|s| s.to_string()).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>()
            && fs::read(drive.join("My files/Revision notes.txt")).ok() == Some(note_b.clone()),
        format!("{r:?} {:?}", listed(&drive)),
    );
    let r = myfiles::install(&drive, 0, &items, &mut |_, _| {});
    check("my files folder: the same files again -> nothing to copy, no space needed", r == Ok(0) && listed(&drive).len() == 5, format!("{r:?}"));
    let mut changed = items[0].clone();
    changed.data = b"new notes\n".to_vec();
    let twice = [changed.clone(), changed.clone()];
    let r = myfiles::install(&drive, u64::MAX, &twice, &mut |_, _| {});
    check(
        "my files folder: a different \"Revision notes.txt\" goes as \"Revision notes 2.txt\" (once, though given twice); the old one stays",
        r == Ok(1) && fs::read(drive.join("My files/Revision notes 2.txt")).ok() == Some(b"new notes\n".to_vec()) && fs::read(drive.join("My files/Revision notes.txt")).ok() == Some(note_b.clone()),
        format!("{r:?} {:?}", listed(&drive)),
    );
    let mut long = items[0].clone();
    long.name = calc_name(&"n".repeat(50), "txt");
    long.data = b"1".to_vec();
    let mut long2 = long.clone();
    long2.data = b"2".to_vec();
    let p = myfiles::plan(&drive, &[long, long2]).unwrap();
    check(
        "my files folder: numbered names stay within 40 characters",
        p.len() == 2 && p.iter().all(|c| c.name.trim_start_matches("My files/").chars().count() <= 40) && p[1].name.ends_with(" 2.txt"),
        format!("{:?}", p.iter().map(|c| &c.name).collect::<Vec<_>>()),
    );
    let full = base.join("full");
    fs::create_dir_all(full.join("My files")).unwrap();
    for k in 0..249 {
        fs::write(full.join(format!("My files/n{k}.txt")), "x").unwrap();
    }
    let r = myfiles::install(&full, u64::MAX, &items[..2], &mut |_, _| {});
    check("my files folder: 249 there + 2 -> refused (250 at most), nothing written", matches!(r, Err(crate::cudb::Fail::Refused(_))) && listed(&full).len() == 249, format!("{r:?}"));

    // With the apps: one space check, then CG100+ and the files.
    let both = base.join("both");
    fs::create_dir_all(&both).unwrap();
    let list = [("CGOS.g3a", "CGOS.g3a")];
    let apps_need = crate::storage::bytes_needed(&both, &[crate::storage::Copy { name: "CGOS.g3a".into(), data: cg.clone() }]);
    let need = apps_need + myfiles::need(&both, &myfiles::plan(&both, &items).unwrap());
    let r = crate::apps::install_all(&both, need - 1, &list, &items, &mut |_, _| {});
    check("my files folder + apps: one byte short of both -> refused, nothing written", r == Err(crate::apps::Fail::NoSpace { need, free: need - 1 }) && fs::read_dir(&both).unwrap().count() == 0, format!("{r:?}"));
    let r = crate::apps::install_all(&both, need, &list, &items, &mut |_, _| {});
    check(
        "my files folder + apps: exactly enough -> CG100+ and 5 files in \"My files\", no CUDB",
        r == Ok(5) && fs::read(both.join("CGOS.g3a")).ok() == Some(cg.clone()) && listed(&both).len() == 5 && !both.join("CUDB").exists(),
        format!("{r:?}"),
    );
    // An older CG100+ on the drive: everything the old way (src/cudb.rs), into \CUDB\.
    let old = base.join("old");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("CGOS.g3a"), b"an older CG100+").unwrap();
    let fmt = myfiles::format_for(fs::read(old.join("CGOS.g3a")).ok().as_deref());
    let olds: Vec<_> = ["Revision notes.txt", "Mark scheme.pdf"].iter().map(|n| myfiles::convert(&src.join(n), fmt, |_, _| {}).unwrap()).collect();
    let r = crate::apps::install_all(&old, u64::MAX, &[], &olds, &mut |_, _| {});
    check(
        "my files folder: a CG100+ from before 1.0.3 on the drive -> converted, into CUDB with INDEX.TXT",
        fmt == Format::Cudb && r == Ok(2) && old.join("CUDB/INDEX.TXT").exists() && !old.join("My files").exists(),
        format!("{fmt:?} {r:?}"),
    );
    let _ = fs::remove_dir_all(&base);
}

/// My files (src/cudb.rs): each kind converted, bad files refused without harm, the index merged, the space check.
fn cudb_checks(check: &mut dyn FnMut(&str, bool, String)) {
    use crate::cudb::{self, Kind};
    use std::fs;
    use std::path::Path;
    let base = std::env::temp_dir().join(format!("cu-selftest-cudb-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let src = base.join("src");
    fs::create_dir_all(&src).unwrap();
    let put = |n: &str, d: &[u8]| {
        fs::write(src.join(n), d).unwrap();
        src.join(n)
    };
    let conv = |p: &Path| cudb::convert(p, |_, _| {});

    let kinds: Vec<_> = ["a.txt", "a.MD", "a.markdown", "a.csv", "a.png", "a.JPG", "a.jpeg", "a.pdf", "a.mp3", "a.docx", "noext"]
        .iter()
        .map(|n| cudb::kind_of(Path::new(n)))
        .collect();
    check(
        "my files: kinds by extension (.docx, .mp3 and no extension refused)",
        kinds == [Some(Kind::Note), Some(Kind::Note), Some(Kind::Note), Some(Kind::Table), Some(Kind::Image), Some(Kind::Image), Some(Kind::Image), Some(Kind::Pdf), None, None, None],
        String::new(),
    );

    // packets: a run, a literal stretch, a run over 128, 130 different pixels
    let mut o = vec![];
    cudb::encode_row(&[1, 1, 1, 2], &mut o);
    let mut o2 = vec![];
    cudb::encode_row(&[7; 300], &mut o2);
    let mut o3 = vec![];
    cudb::encode_row(&(0..130u16).collect::<Vec<_>>(), &mut o3);
    check(
        "my files: row packets as docs/cudb.md (runs, literals, 128 caps)",
        o == [130, 0, 1, 0, 0, 2] && o2 == [255, 0, 7, 255, 0, 7, 171, 0, 7] && o3.len() == 2 + 2 * 130 && o3[0] == 127 && o3[257] == 1,
        format!("{o:?} {o2:?}"),
    );

    // text
    let note = conv(&put("Revision notes.txt", b"Costs \xa3 5 \x96 caf\xe9\r\nline 2\r\n"));
    check(
        "my files: Windows-1252 note -> UTF-8, CRLF -> LF, title from the name",
        note.as_ref().is_ok_and(|i| i.kind == Kind::Note && i.ext == ".TXT" && i.title == "Revision notes" && i.data == "Costs £ 5 – café\nline 2\n".as_bytes()),
        format!("{:?}", note.as_ref().map(|i| String::from_utf8_lossy(&i.data).into_owned())),
    );
    let sheet = conv(&put("Formulae.md", b"# Calculus\n\nThe derivative of $x^n$ is $nx^{n-1}$.\n"));
    let md = conv(&put("plain.md", b"# Just text\nIt costs \\$5 or \\$6.\n"));
    let txt = conv(&put("dollars.txt", b"$x$ and $y$\n"));
    check(
        "my files: .md with $maths$ -> sheet; without (or \\$) -> note .MD; .txt stays a note",
        sheet.as_ref().is_ok_and(|i| i.kind == Kind::Sheet && i.ext == ".MD")
            && md.as_ref().is_ok_and(|i| i.kind == Kind::Note && i.ext == ".MD")
            && txt.as_ref().is_ok_and(|i| i.kind == Kind::Note && i.ext == ".TXT"),
        String::new(),
    );
    let csv = conv(&put("Results.csv", b"Name,Score\nA,1\nB,\"2,5\"\n"));
    let csv_bad = conv(&put("bad.csv", b"Name,Note\nA,\"two\nlines\"\n"));
    check(
        "my files: table kept as it is; a quoted cell over a line end refused",
        csv.as_ref().is_ok_and(|i| i.kind == Kind::Table && i.ext == ".CSV" && i.data == b"Name,Score\nA,1\nB,\"2,5\"\n") && csv_bad.is_err(),
        format!("{csv_bad:?}"),
    );
    let long = conv(&put("long.txt", &vec![b'a'; 70_000]));
    check("my files: a 70 KB note is copied, with a note that the calculator shows 64 KB", long.as_ref().is_ok_and(|i| i.note.as_deref().is_some_and(|n| n.contains("64 KB"))), String::new());

    // pictures
    let mut im = image::RgbaImage::from_pixel(300, 200, image::Rgba([255, 0, 0, 0]));
    for y in 50..150 {
        for x in 100..200 {
            im.put_pixel(x, y, image::Rgba([0, 90, 200, 255]));
        }
    }
    let png = src.join("Circle.png");
    im.save(&png).unwrap();
    let pic = conv(&png);
    let back = pic.as_ref().ok().and_then(|i| cudb::decode_page(&i.data, 0).ok());
    let px = |b: &(u32, u32, Vec<u8>), x: u32, y: u32| {
        let i = ((y * b.0 + x) * 3) as usize;
        [b.2[i], b.2[i + 1], b.2[i + 2]]
    };
    check(
        "my files: PNG -> .CUI round trip, see-through -> white, colours to RGB565",
        pic.as_ref().is_ok_and(|i| i.kind == Kind::Image && i.ext == ".CUI" && i.pages == 1 && i.note.is_none())
            && back.as_ref().is_some_and(|b| b.0 == 300 && b.1 == 200 && px(b, 5, 5) == [248, 252, 248] && px(b, 150, 100) == [0, 88, 200]),
        format!("{:?}", back.as_ref().map(|b| (b.0, b.1, px(b, 5, 5), px(b, 150, 100)))),
    );
    let jpg = src.join("Big photo.jpg");
    image::RgbImage::from_pixel(3000, 2000, image::Rgb([30, 160, 60])).save(&jpg).unwrap();
    let big = conv(&jpg);
    let bb = big.as_ref().ok().and_then(|i| cudb::decode_page(&i.data, 0).ok());
    check(
        "my files: 3000 x 2000 JPEG fitted to 972 x 648 (into 1152 x 648)",
        bb.as_ref().is_some_and(|b| (b.0, b.1) == (972, 648)) && big.as_ref().is_ok_and(|i| i.note.as_deref() == Some("made 972 x 648 (it was 3000 x 2000)")),
        format!("{:?}", big.as_ref().map(|i| i.note.clone())),
    );

    // PDF
    let pdf_bytes = tiny_pdf();
    let pdf = conv(&put("Sheet 1.pdf", &pdf_bytes));
    let p0 = pdf.as_ref().ok().and_then(|i| cudb::decode_page(&i.data, 0).ok());
    let p1 = pdf.as_ref().ok().and_then(|i| cudb::decode_page(&i.data, 1).ok());
    check(
        "my files: PDF -> 2 pages, 768 wide (tall page capped by width too), drawn",
        pdf.as_ref().is_ok_and(|i| i.kind == Kind::Pdf && i.pages == 2)
            && p0.as_ref().is_some_and(|b| (b.0, b.1) == (768, 384) && px(b, 192, 230) == [0, 0, 248] && px(b, 20, 20) == [248, 252, 248])
            && p1.as_ref().is_some_and(|b| b.0 == 768 && b.1 == 1536 && px(b, 300, 1500) == [248, 0, 0]),
        format!("{:?} {:?}", p0.as_ref().map(|b| (b.0, b.1, px(b, 192, 230))), p1.as_ref().map(|b| (b.0, b.1))),
    );

    // bad files: refused, said why, nothing panics
    fs::create_dir_all(src.join("folder.txt")).unwrap();
    let bad = [
        ("broken.png", put("broken.png", &b"\x89PNG\r\n\x1a\nnot really"[..].repeat(10))),
        ("png named .jpg", {
            let p = src.join("photo.jpg");
            fs::copy(&png, &p).unwrap();
            p
        }),
        ("broken.pdf", put("broken.pdf", b"%PDF-1.4\n garbage")),
        ("half a PDF", put("half.pdf", &pdf_bytes[..pdf_bytes.len() / 2])),
        ("empty.txt", put("empty.txt", b"")),
        ("binary .txt", put("binary.txt", b"abc\0def")),
        ("a folder", src.join("folder.txt")),
        ("song.mp3", put("song.mp3", b"ID3")),
        ("2 MB .txt", put("huge.txt", &vec![b'a'; 2 << 20])),
        ("missing", src.join("gone.png")),
    ];
    let mut said = vec![];
    for (what, p) in &bad {
        match conv(p) {
            Err(e) if !e.is_empty() => said.push(format!("{what}: {e}")),
            other => said.push(format!("{what}: TOOK IT {:?}", other.map(|i| i.kind))),
        }
    }
    // A PNG named .jpg is still a picture, and hayro rebuilds half a PDF's missing xref: both may be taken.
    // Everything else must be refused; nothing may panic (a panic would end the selftest here).
    let wrong: Vec<_> = said.iter().filter(|s| s.contains("TOOK IT") && !s.starts_with("png named .jpg") && !s.starts_with("half a PDF")).collect();
    check("my files: 8 bad files refused with a reason, 2 odd ones no panic", wrong.is_empty() && said.len() == bad.len(), format!("{wrong:?}"));

    // the drive: index, merge, names, space
    let items: Vec<_> = [&note, &sheet, &csv, &pic, &pdf].iter().map(|r| r.as_ref().unwrap().clone()).collect();
    let drive = base.join("drive");
    fs::create_dir_all(&drive).unwrap();
    fs::write(drive.join("CGOS.g3a"), b"app").unwrap();
    let plan = cudb::plan(&cudb::read_drive(&drive), &items).unwrap();
    let need = cudb::need(&drive, &plan);
    let r = cudb::install(&drive, need - 1, &items, &mut |_, _| {});
    check("my files: one byte short -> refused, nothing written", matches!(r, Err(cudb::Fail::NoSpace { .. })) && !drive.join("CUDB").exists(), format!("{r:?} needs {need}"));
    let r = cudb::install(&drive, need, &items, &mut |_, _| {});
    let index = fs::read_to_string(drive.join("CUDB/INDEX.TXT")).unwrap_or_default();
    let want = "CUDB 1\nnote\tREVISION.TXT\tRevision notes\nsheet\tFORMULAE.MD\tFormulae\ntable\tRESULTS.CSV\tResults\nimage\tCIRCLE.CUI\tCircle\npdf\tSHEET_1.CUI\tSheet 1\n";
    check(
        "my files: exactly enough -> 5 copied, INDEX.TXT last, the files byte for byte",
        r == Ok(5) && index == want && plan.files.last().is_some_and(|c| c.name == "CUDB/INDEX.TXT") && fs::read(drive.join("CUDB/CIRCLE.CUI")).ok() == Some(items[3].data.clone()),
        format!("{r:?} {index:?}"),
    );
    let t1 = fs::metadata(drive.join("CUDB/INDEX.TXT")).and_then(|m| m.modified()).ok();
    let r = cudb::install(&drive, 0, &items, &mut |_, _| {});
    let t2 = fs::metadata(drive.join("CUDB/INDEX.TXT")).and_then(|m| m.modified()).ok();
    check("my files: the same files again -> nothing to copy (0 free is fine)", r == Ok(0) && t1 == t2, format!("{r:?}"));

    // a different file with a name already used, a file there that the index doesn't list, a comment kept
    fs::write(drive.join("CUDB/INDEX.TXT"), format!("{want}# my own comment\n")).unwrap();
    fs::write(drive.join("CUDB/RESULTS1.CSV"), b"left over").unwrap();
    let csv2 = conv(&put("Results.csv", b"Name,Score\nC,3\n")).unwrap();
    let r = cudb::install(&drive, u64::MAX, &[csv2], &mut |_, _| {});
    let index = fs::read_to_string(drive.join("CUDB/INDEX.TXT")).unwrap_or_default();
    check(
        "my files: merge keeps every line; a taken name -> RESULTS2.CSV",
        r == Ok(1) && index == format!("{want}# my own comment\ntable\tRESULTS2.CSV\tResults\n") && fs::read(drive.join("CUDB/RESULTS1.CSV")).ok().as_deref() == Some(&b"left over"[..]),
        format!("{r:?} {index:?}"),
    );

    let snap = |d: &Path| {
        let mut v: Vec<_> = fs::read_dir(d.join("CUDB")).unwrap().flatten().map(|e| (e.file_name(), fs::read(e.path()).unwrap())).collect();
        v.sort();
        v
    };
    let one = vec![items[0].clone()];
    let mut refused = vec![];
    for (what, idx) in [
        ("newer version", "CUDB 2\n".to_string()),
        ("not an index", "hello\n".to_string()),
        ("200 entries", format!("CUDB 1\n{}", (0..200).map(|i| format!("note\tN{i}.TXT\tN{i}\n")).collect::<String>())),
        ("32 KB index", format!("CUDB 1\n{}", "# padding padding padding padding\n".repeat(1000))),
    ] {
        fs::write(drive.join("CUDB/INDEX.TXT"), &idx).unwrap();
        let before = snap(&drive);
        let r = cudb::install(&drive, u64::MAX, &one, &mut |_, _| {});
        refused.push((what, matches!(r, Err(cudb::Fail::Refused(_))) && snap(&drive) == before));
    }
    check("my files: refused, nothing written: newer index, not an index, 200 entries, 32 KB", refused.iter().all(|r| r.1), format!("{refused:?}"));
    // Apps and My files together: one space check before anything is written.
    let cg = crate::payload::get("CGOS.g3a").unwrap();
    let list = [("CGOS.g3a", "CGOS.g3a")];
    let both = base.join("both");
    fs::create_dir_all(&both).unwrap();
    let apps_need = crate::storage::bytes_needed(&both, &[crate::storage::Copy { name: "CGOS.g3a".into(), data: cg.clone() }]);
    let mine_need = cudb::need(&both, &cudb::plan(&cudb::read_drive(&both), &items).unwrap());
    let need = apps_need + mine_need;
    let r = crate::apps::install_all(&both, need - 1, &list, &items, &mut |_, _| {});
    let empty = fs::read_dir(&both).unwrap().count() == 0;
    check("my files + apps: one byte short of both -> refused, nothing written (not even the app)", r == Err(crate::apps::Fail::NoSpace { need, free: need - 1 }) && empty, format!("{r:?}"));
    fs::create_dir_all(both.join("CUDB")).unwrap();
    fs::write(both.join("CUDB/INDEX.TXT"), "CUDB 2\n").unwrap();
    let r = crate::apps::install_all(&both, u64::MAX, &list, &items, &mut |_, _| {});
    check("my files + apps: a newer index -> refused before the app is copied", matches!(r, Err(crate::apps::Fail::Refused(_))) && !both.join("CGOS.g3a").exists(), format!("{r:?}"));
    fs::remove_dir_all(both.join("CUDB")).unwrap();
    let r = crate::apps::install_all(&both, need, &list, &items, &mut |_, _| {});
    check(
        "my files + apps: exactly enough -> CG100+ and 5 files, read back",
        r == Ok(5) && fs::read(both.join("CGOS.g3a")).ok() == Some(cg.clone()) && fs::read(both.join("CUDB/SHEET_1.CUI")).ok() == Some(items[4].data.clone()),
        format!("{r:?} needs {need}"),
    );

    let names: Vec<_> = ["Notes", "Notes", "Notes!", "  ", "été 2025 — maths", "ABCDEFGHIJKLMNOP"]
        .iter()
        .map(|t| cudb::Item { src: Default::default(), kind: Kind::Note, title: t.to_string(), ext: ".TXT", data: t.as_bytes().to_vec(), pages: 0, note: None, name: String::new() })
        .collect();
    let fresh = cudb::Have { index: None, files: vec![] };
    let p = cudb::plan(&fresh, &names).unwrap();
    let got: Vec<_> = p.files.iter().map(|c| c.name.as_str()).collect();
    check(
        "my files: 8.3 names, unique (NOTES, NOTES1, NOTES2, FILE, T_2025_M, ABCDEFGH)",
        got == ["CUDB/NOTES.TXT", "CUDB/NOTES1.TXT", "CUDB/NOTES2.TXT", "CUDB/FILE.TXT", "CUDB/T_2025_M.TXT", "CUDB/ABCDEFGH.TXT", "CUDB/INDEX.TXT"],
        format!("{got:?}"),
    );
    check(
        "my files: titles from names (40 characters, no TABs)",
        cudb::title_of(Path::new("/x/a\tb.txt")) == "a b" && cudb::title_of(Path::new(&format!("/x/{}.txt", "é".repeat(50)))).chars().count() == 40,
        String::new(),
    );
    let _ = fs::remove_dir_all(&base);
}
