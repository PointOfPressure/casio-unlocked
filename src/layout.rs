//! How the calculator's storage is laid out, and whether a write may keep the files that are on it.
//!
//! The OS keeps its files in 128 KiB flash blocks. CASIO's 02.20 (and our jailbreak of it) uses 61 of them,
//! 4.7 MB; the storage unlock uses 142, 15 MB. An OS can't read a storage written in another layout: it stops
//! at "File System ERROR". So every OS write that changes the layout blanks the storage in the same session,
//! and every one of those needs the files copied to the computer first (src/files.rs).
//!
//! Where the layout comes from, best first:
//! 1. The OS on the calculator itself, asked in the same flasher session, right before the write: the
//!    flasher's verify command sums any range and says yes or no (`probe`). It's first tried on bytes the
//!    calculator just sent, once right and once wrong, so a flasher that doesn't do this can't mislead us.
//! 2. The size of its drive in USB Flash mode, if the app saw it on the way here.
//! If neither says, nothing is written: the app asks for USB Flash mode.

use crate::proto::{self, BOOT_READ, Event, Fail, R, Transport, USER_ADDR, USER_LEN, sum16};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    /// 4.7 MB: CASIO's OS, every plain jailbreak, and every OS that isn't 02.20 or the 875's 02.00.
    Stock,
    /// 15.0 MB: the storage unlock (142 blocks, 119 of them files).
    Big,
    /// Any other storage patch: the earlier 14.1, 12.8 and 8.8 MB tests.
    Other,
}

/// The drive's size as the file system gives it (statvfs, GetDiskFreeSpaceEx).
pub const STOCK_BYTES: u64 = 4_739_072;
pub const BIG_BYTES: u64 = 15_024_128;

impl Layout {
    /// Both sizes within 2%: another cluster size or Windows' rounding still counts. Between and around
    /// them is some other patch, which is never read as stock.
    pub fn from_drive(total: u64) -> Layout {
        let near = |want: u64| total.abs_diff(want) <= want / 50;
        if near(STOCK_BYTES) {
            Layout::Stock
        } else if near(BIG_BYTES) {
            Layout::Big
        } else {
            Layout::Other
        }
    }
    /// What fits on the drive in this layout. Only asked for layouts this app writes.
    pub fn bytes(self) -> u64 {
        if self == Layout::Big { BIG_BYTES } else { STOCK_BYTES }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Layout::Stock => "stock",
            Layout::Big => "big",
            Layout::Other => "other",
        }
    }
    pub fn from_tag(s: &str) -> Option<Layout> {
        [Layout::Stock, Layout::Big, Layout::Other].into_iter().find(|l| l.tag() == s)
    }
}

/// What the flasher says is on the calculator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// An OS that starts, with this storage layout.
    Runs(Layout),
    /// No OS that starts: an earlier write was cut off. The storage, from which blocks hold anything.
    NoOs(Data),
    /// The flasher doesn't answer range checks the way it should.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Data {
    Blank,
    /// Only the blocks CASIO's layout uses.
    Stock,
    /// Blocks past them too.
    Big,
}

const P2: u32 = 0xA000_0000;
const OS_HEAD: u32 = P2 + 0x20000;
/// `mov #61,r1; mov #38,r2` and what follows, in each OS's storage driver (CG100-KNOWLEDGE 28). The code is the
/// same in both, only the place differs. Every other OS has no storage patch.
const CONFIGS: [(&[u8; 10], u32); 2] = [(b"02.20.0000", P2 + 0x3A_EF02), (b"02.00.0000", P2 + 0x34_9EAA)];
const CONFIG_STOCK: [u8; 10] = [0xE1, 0x3D, 0xE2, 0x26, 0x55, 0x43, 0x15, 0x72, 0x55, 0x43];
const CONFIG_BIG: [u8; 10] = [0xE1, 0x47, 0xE2, 0x77, 0x55, 0x43, 0x15, 0x72, 0x41, 0x00];
/// The first flash past CASIO's 61 blocks, and what one blank check covers. The flasher only gives a 16-bit
/// sum, and 64 KiB of any one byte adds up to the same as 64 KiB of FF: so less than that at a time.
const PAST_STOCK: u32 = P2 + 0x142_0000;
const PIECE: usize = 0xF000;

/// The storage config bytes as the selftest finds them in our images.
pub fn config_of(img: &[u8]) -> Option<Layout> {
    let ver = img.get(0x20020..0x2002A)?;
    let at = (CONFIGS.iter().find(|(v, _)| &v[..] == ver)?.1 - P2) as usize;
    match img.get(at..at + 10)? {
        b if b == CONFIG_STOCK => Some(Layout::Stock),
        b if b == CONFIG_BIG => Some(Layout::Big),
        _ => None,
    }
}

struct Probe<'a>(&'a mut dyn Transport);

impl Probe<'_> {
    /// Byte by byte: other bytes in this place can have the same sum, a single byte can't.
    fn is(&mut self, addr: u32, want: &[u8]) -> R<bool> {
        for (i, &b) in want.iter().enumerate() {
            if !proto::ask_sum(self.0, addr + i as u32, 1, sum16(&[b]))? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// For a short range (up to 257 bytes) only FF gives this sum.
    fn blank(&mut self, addr: u32, len: usize) -> R<bool> {
        proto::ask_sum(self.0, addr, len, (len as u32).wrapping_mul(0xFF).wrapping_neg() as u16)
    }
    /// In pieces, so no answer takes the calc long.
    fn all_blank(&mut self, from: u32, to: u32) -> R<bool> {
        let mut a = from;
        while a < to {
            let n = PIECE.min((to - a) as usize);
            if !self.blank(a, n)? {
                return Ok(false);
            }
            a += n as u32;
        }
        Ok(true)
    }
    /// The range check works here: right about bytes this calc just sent, and not just saying yes.
    fn works(&mut self, boot: &[u8]) -> R<bool> {
        let b = &boot[..0x100];
        Ok(proto::ask_sum(self.0, P2, b.len(), sum16(b))? && !proto::ask_sum(self.0, P2, b.len(), sum16(b) ^ 1)?)
    }
}

/// Asks the running flasher what's on the calculator. Reads only.
pub fn probe(tr: &mut dyn Transport, boot: &[u8]) -> R<Found> {
    debug_assert!(boot.len() == BOOT_READ);
    let mut p = Probe(tr);
    if !p.works(boot)? {
        return Ok(Found::Unknown);
    }
    if !p.is(OS_HEAD, b"CASIOWIN")? {
        let end = USER_ADDR + USER_LEN as u32;
        let data = if !p.all_blank(PAST_STOCK, end)? {
            Data::Big
        } else if !p.all_blank(USER_ADDR, PAST_STOCK)? {
            Data::Stock
        } else {
            Data::Blank
        };
        return Ok(Found::NoOs(data));
    }
    // The storage patch only exists for these two.
    for (ver, at) in CONFIGS {
        if p.is(OS_HEAD + 0x20, ver)? {
            return Ok(Found::Runs(if p.is(at, &CONFIG_STOCK)? {
                Layout::Stock
            } else if p.is(at, &CONFIG_BIG)? {
                Layout::Big
            } else {
                Layout::Other
            }));
        }
    }
    Ok(Found::Runs(Layout::Stock))
}

/// What the app knows besides: the drive it saw in USB Flash mode, and whether its files are all saved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Known {
    pub seen: Option<Layout>,
    pub saved: bool,
}

/// May an OS that keeps its files as `want` be written, and does the storage have to be blanked for it?
/// Ok(true) = blank it. It never says that unless every file is saved on the computer.
pub fn decide(found: Found, known: Known, want: Layout) -> R<bool> {
    let need = |s: &str| if known.saved { Ok(true) } else { Err(Fail::NeedFiles(s.into())) };
    match found {
        Found::Runs(on_calc) => {
            // Saved from one calculator, writing to another: its files would be gone for good.
            if let (true, Some(s)) = (known.saved, known.seen)
                && s != on_calc
                && s != Layout::Other
                && on_calc != Layout::Other
            {
                return Err(Fail::Refused(
                    "This isn't the calculator the files were copied from: its storage is laid out differently. Nothing was written. Plug in the one you started with.".into(),
                ));
            }
            if on_calc == want { Ok(false) } else { need(&format!("the storage is {}, this OS needs {}", on_calc.tag(), want.tag())) }
        }
        // Nothing left to lose: the storage was blanked, then the OS write was cut off.
        Found::NoOs(Data::Blank) => Ok(false),
        Found::NoOs(_) if known.saved => Ok(true),
        // Files without an OS can't be copied off. The OS that matches them brings them back.
        Found::NoOs(d) => match (d, want) {
            (Data::Stock, Layout::Stock) | (Data::Big, Layout::Big) => Ok(false),
            (Data::Big, _) => Err(Fail::Refused(
                "An earlier write was cut off, and the calculator's files are still in the 15 MB storage. Nothing was written. Untick Legacy storage and press Jailbreak: that brings the calculator and its files back.".into(),
            )),
            _ => Err(Fail::Refused(
                "An earlier write was cut off, and the calculator's files are still in the 4.7 MB storage. Nothing was written. Tick Legacy storage and press Jailbreak: that brings the calculator and its files back.".into(),
            )),
        },
        Found::Unknown => match known.seen {
            Some(s) if s == want => Ok(false),
            _ => need("the storage layout isn't known"),
        },
    }
}

pub fn log_line(found: Found, known: Known, want: Layout) -> Event {
    Event::Status(format!("storage check: {found:?}, known {known:?}, writing for {}", want.tag()))
}
