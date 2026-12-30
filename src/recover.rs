//! Erase and restore: brings back a model 875 that starts but can't read its storage ("File System ERROR"),
//! from OS Update mode. Blanks the storage, then writes CASIO's own OS: 02.00 or 02.20, whichever it runs.
//!
//! The checks, their order and the two ranges are those of the tool that did this on a real 875 on 22 Dec 2026
//! (7.7 minutes, no retries), with 02.00. CASIO's 02.20 has only been put back this way in an emulator. This file is that code moved
//! into the installer; it has not been run on a calculator itself.
//!
//! What gets written, in this order (proto::stage_write): 0x0C80000-0x1FFFFFF with FF, verified; then
//! 0x0020000-0x0B5FFFF with CASIO's OS, verified. Nothing below 0x20000 is ever written: that's the start-up
//! code and data that differs per calculator.

use crate::payload::{self, Kit};
use crate::proto::{self, CheckOpts, Event, Fail, ID_IN_BOOT, OS_START, R, Transport, USER_ADDR, USER_LEN, Write, ask_sum, sum16};

/// Pinned here as well as in payload/SHA256SUMS, which isn't in the repository: only these exact images.
const SHA_200: &str = "c0429c0aabe0bbbfe921d8ed541d698d1cf45f0167d80968bcb42ef814d35dbe";
/// CASIO's 02.20 for an 875 from OS_START on, which is all that is written: as read off a real 875 (27 Dec 2026). What the
/// payload's file has before that is an 876's.
const SHA_220: &str = "4077414f417d0c500d299430c4c887927f529fd497abbb9fba105342d7eb79e3";
/// The first 64 KiB of an 875, off the same calculator. CASIO's 02.00 for the 875 has them too (the selftest checks it).
pub const SHA_BOOT_875: &str = "794766f36adc4ed338e114be34ebfb583e9b3aa28ce975153467616b0c271f6e";

/// Which OS goes back. No version means the last write was cut off: then 02.20. The storage is blanked first, so nothing on
/// the calculator has to match it.
pub fn kit(ver: Option<&str>) -> Kit {
    match ver {
        Some(v) if v.starts_with("02.00.") => Kit::M875,
        _ => Kit::M875Os220,
    }
}

fn image(k: Kit) -> (&'static str, &'static str) {
    if k == Kit::M875Os220 { ("os-2.20-stock-875.bin", SHA_220) } else { ("os-2.00-stock-875.bin", SHA_200) }
}

const FLASH: u32 = 0xA000_0000;
const MB16: u32 = 0x100_0000;
const _: () = assert!(OS_START == 0x20000 && proto::FLASH_ADDR == FLASH + 0x20000 && proto::OS_END == 0xB6_0000);
const _: () = assert!(USER_ADDR == FLASH + 0xC8_0000 && USER_LEN == 0x200_0000 - 0xC8_0000);

/// Everything that has to be true of this calculator before its first erase, then what to write. Reads only.
pub fn prepare(tr: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)) -> R<Write> {
    prepare_with(whole(kit(ver)).map_err(|e| Fail::Refused(format!("CASIO's OS file can't be used: {e}. Nothing was written.")))?, tr, ver, boot, ev)
}

/// CASIO's OS behind an 875's own start-up code: the 02.20 in the payload has an 876's. That part is only compared with
/// the calculator's, never written.
pub fn whole(k: Kit) -> anyhow::Result<Vec<u8>> {
    let mut img = payload::get(image(k).0)?;
    if k == Kit::M875Os220 {
        let own = payload::get(image(Kit::M875).0)?;
        anyhow::ensure!(payload::sha256_hex(&own[..proto::BOOT_READ]) == SHA_BOOT_875, "the 875's start-up code is another one");
        img[..OS_START].copy_from_slice(&own[..OS_START]);
    }
    Ok(img)
}

/// `prepare` with the image handed in, so the selftest can hand in a wrong one.
pub fn prepare_with(mut img: Vec<u8>, tr: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)) -> R<Write> {
    let no = |s: String| Err(Fail::Refused(format!("{s} Nothing was written.")));
    let (name, want) = image(kit(ver));
    let sha = payload::sha256_hex(if kit(ver) == Kit::M875Os220 { img.get(OS_START..).unwrap_or(&[]) } else { &img });
    if sha != want {
        return no(format!("CASIO's OS file is the wrong one (SHA-256 {sha})."));
    }
    proto::check_image(&img)?;
    let model = &boot[ID_IN_BOOT..ID_IN_BOOT + 3];
    if model != b"875" {
        return no(format!("Erase and restore is only for model 875, and this is model {}.", proto::show(model)));
    }
    // The installer's rule for an 875 (payload::pick). No version: the flasher was still running, as after a
    // write that was cut off; the checks below still have to pass.
    if let Some(v) = ver.filter(|v| {
        let known = v.starts_with("02.00.0202") || v.starts_with("02.00.2202") || v.starts_with("02.20.");
        !known
    }) {
        return no(format!("This 875 is on {v}. Only 02.00.0202, 02.00.2202 and 02.20 are supported."));
    }
    if boot[..] != img[..boot.len()] {
        return no("This calculator's start-up code isn't the one this restore was made for.".into());
    }
    ev(Event::Status("check: model 875, start-up code same as CASIO's (64 KiB)".into()));
    // Right about bytes we just read, and says no to a wrong sum: then its answers mean something.
    let s = sum16(&boot[..0x100]);
    if !(ask_sum(tr, FLASH, 0x100, s)? && !ask_sum(tr, FLASH, 0x100, s ^ 1)?) {
        return no("The calculator's answers about its memory can't be trusted.".into());
    }
    // On a 16 MB chip the storage addresses would wrap round onto the start-up code.
    for (off, len) in [(0x0u32, 0x100usize), (0x300, 0x100), (0x4000, 0x1000), (0x8000, 0x1000), (0xF000, 0x1000)] {
        let sum = sum16(&boot[off as usize..off as usize + len]);
        let here = ask_sum(tr, FLASH + off, len, sum)?;
        let high = ask_sum(tr, FLASH + off + MB16, len, sum)?;
        if !here || high {
            return no(format!("Can't be sure this calculator has a 32 MB chip ({off:#x}: here {here}, 16 MB higher {high})."));
        }
    }
    ev(Event::Status("check: memory answers are right, 32 MB chip".into()));
    ev(Event::Image(name.into()));
    let strict = CheckOpts { allow_boot_mismatch: false, allow_model_mismatch: false, expect_version: None };
    proto::check_before_write(&mut img, boot, ver, &strict, ev)?;
    Ok(Write { img, wipe: true })
}
