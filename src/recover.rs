//! Erase and restore: brings back a model 875 that starts but can't read its storage ("File System ERROR"),
//! from OS Update mode. Blanks the storage, then writes CASIO's own 02.00.
//!
//! The checks, their order and the two ranges are those of the tool that did this on a real 875 on 22 Dec 2026
//! (7.7 minutes, no retries). This file is that code moved into the installer; it has not been run on a
//! calculator itself.
//!
//! What gets written, in this order (proto::stage_write): 0x0C80000-0x1FFFFFF with FF, verified; then
//! 0x0020000-0x0B5FFFF with CASIO's OS, verified. Nothing below 0x20000 is ever written: that's the start-up
//! code and data that differs per calculator.

use crate::payload;
use crate::proto::{self, CheckOpts, Event, Fail, ID_IN_BOOT, OS_START, R, Transport, USER_ADDR, USER_LEN, Write, ask_sum, sum16};

const IMAGE: &str = "os-2.00-stock-875.bin";
/// Pinned here as well as in payload/SHA256SUMS, which isn't in the repository: only this exact image.
pub const IMAGE_SHA: &str = "c0429c0aabe0bbbfe921d8ed541d698d1cf45f0167d80968bcb42ef814d35dbe";

const FLASH: u32 = 0xA000_0000;
const MB16: u32 = 0x100_0000;
const _: () = assert!(OS_START == 0x20000 && proto::FLASH_ADDR == FLASH + 0x20000 && proto::OS_END == 0xB6_0000);
const _: () = assert!(USER_ADDR == FLASH + 0xC8_0000 && USER_LEN == 0x200_0000 - 0xC8_0000);

/// Everything that has to be true of this calculator before its first erase, then what to write. Reads only.
pub fn prepare(tr: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)) -> R<Write> {
    let img = payload::get(IMAGE).map_err(|e| Fail::Refused(format!("CASIO's OS file can't be used: {e}. Nothing was written.")))?;
    prepare_with(img, tr, ver, boot, ev)
}

/// `prepare` with the image handed in, so the selftest can hand in a wrong one.
pub fn prepare_with(mut img: Vec<u8>, tr: &mut dyn Transport, ver: Option<&str>, boot: &[u8], ev: &mut dyn FnMut(Event)) -> R<Write> {
    let no = |s: String| Err(Fail::Refused(format!("{s} Nothing was written.")));
    let sha = payload::sha256_hex(&img);
    if sha != IMAGE_SHA {
        return no(format!("CASIO's OS file is the wrong one (SHA-256 {sha})."));
    }
    proto::check_image(&img)?;
    let model = &boot[ID_IN_BOOT..ID_IN_BOOT + 3];
    if model != b"875" {
        return no(format!("Erase and restore is only for model 875, and this is model {}.", proto::show(model)));
    }
    // The installer's rule for an 875 (payload::pick). No version: the flasher was still running, as after a
    // write that was cut off; the checks below still have to pass.
    if let Some(v) = ver.filter(|v| !v.starts_with("02.00.0202") && !v.starts_with("02.00.2202")) {
        return no(format!("This 875 is on {v}. Only 02.00.0202 and 02.00.2202 are supported."));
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
    ev(Event::Image(IMAGE.into()));
    let strict = CheckOpts { allow_boot_mismatch: false, allow_model_mismatch: false, expect_version: None };
    proto::check_before_write(&mut img, boot, ver, &strict, ev)?;
    Ok(Write { img, wipe: true })
}
