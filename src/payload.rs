//! Files built into the binary (zstd, see tools/pack-payload.sh), checked against payload/SHA256SUMS.

use sha2::{Digest, Sha256};
use std::io::Read;

macro_rules! zst {
    ($name:literal) => {
        ($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/", $name, ".zst")).as_slice())
    };
}

/// eActivity's part file: .CGEACT.CGP, or CGEACT.CGP in a build from before 29 Dec 2026. build.rs sees which is in payload/.
pub const EACT_PART: &str = env!("CG_EACT_PART");

const FILES: &[(&str, &[u8])] = &[
    zst!("flasher-bfd.bin"),
    zst!("os-pair.bin"),
    zst!("menu-876.bin"),
    zst!("menu-875.bin"),
    zst!("CGDoom.g3a"),
    zst!("DOOM1.WAD"),
    zst!("BadApple.g3a"),
    zst!("BADAPPLE.BIN"),
    zst!("NESizm.g3a"),
    zst!("Prizoop.g3a"),
    zst!("Abyss.g3a"),
    zst!("ABYSS.DAT"),
    zst!("Pips.g3a"),
    zst!("Duet.g3a"),
    zst!("Maverick.g3a"),
    zst!("MOMENTO.g3a"),
    zst!("DCGE.g3a"),
    zst!("ProtoMin.g3a"),
    zst!("EACT.g3a"),
    (EACT_PART, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/", env!("CG_EACT_PART"), ".zst")).as_slice()),
    zst!("NOTES.BIN"),
    zst!("os-2.20-stock-876.bin.patch"),
    zst!("os-2.00-stock-875.bin.patch"),
    zst!("os-2.20-cu-875.bin.patch"),
    zst!("os-2.20-cu-876-storage.bin.patch"),
];

/// The files in this build are made up (tools/stub-payload.py): it runs its tests, and refuses every real calculator.
pub const STANDIN: bool = cfg!(standin);
pub const STANDIN_SAYS: &str = "This build has made-up files in place of the real ones (tools/stub-payload.py), so it doesn't open a calculator.";

/// CG100+'s own files, whichever payload/ holds (build.rs).
const CGPLUS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/cgplus_files.rs"));

fn files() -> impl Iterator<Item = &'static (&'static str, &'static [u8])> {
    FILES.iter().chain(CGPLUS)
}

/// Files cut out of a built-in file: (name, container, offset). Length comes from SIZES. Both OS images
/// share one stream because they share most of their bytes (tools/pack-payload.sh).
const SLICES: &[(&str, &str, usize)] = &[
    ("os-2.20-cu-876.bin", "os-pair.bin", 0),
    ("os-2.00-cu-875.bin", "os-pair.bin", 11927552),
];

/// Files built at run time from a built-in file and a patch (tools/mkpatch.py). The result is checked
/// against payload/SHA256SUMS like every other file, so a wrong base or patch can't get through.
/// The stock images are CASIO's OS (tools/prove-stock.sh): the jailbreak image with our hook undone.
const DERIVED: &[(&str, &str, &str)] = &[
    ("os-2.20-stock-876.bin", "os-2.20-cu-876.bin", "os-2.20-stock-876.bin.patch"),
    ("os-2.00-stock-875.bin", "os-2.00-cu-875.bin", "os-2.00-stock-875.bin.patch"),
    // FL74: the 02.20 images for a model 875 are the 876's with the model ID at 0xB5FE80 set to 875. CASIO's checksum
    // doesn't cover it, and the calc's own ID is copied over it before any write.
    ("os-2.20-cu-875.bin", "os-2.20-cu-876.bin", "os-2.20-cu-875.bin.patch"),
    ("os-2.20-stock-875.bin", "os-2.20-cu-875.bin", "os-2.20-stock-876.bin.patch"),
    // The storage unlock: the jailbreak image with tools/make-storage-patch.py run on it (142 blocks, 119
    // of them files, and all 142 erased by the OS's Initialize All). tools/prove-storage.py compares it with the
    // image tested on an 876, which still erased 61. The 875's below has the fix and runs on a real one; an 876 hasn't had it.
    ("os-2.20-cu-876-storage.bin", "os-2.20-cu-876.bin", "os-2.20-cu-876-storage.bin.patch"),
    // The 875 on 02.20: the same with the ID of an 875. It runs on a real 875 since 27 Dec 2026.
    ("os-2.20-cu-875-storage.bin", "os-2.20-cu-876-storage.bin", "os-2.20-cu-875.bin.patch"),
];

const SUMS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/SHA256SUMS"));
/// Unpacked size of each built-in file, so the Apps step can add up a selection without unpacking it.
const SIZES: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/SIZES"));

/// Unpacked size in bytes. The selftest checks it against the unpacked file.
pub fn size(name: &str) -> u64 {
    SIZES
        .lines()
        .find_map(|l| l.split_once("  ").filter(|(_, n)| *n == name).and_then(|(s, _)| s.parse().ok()))
        .unwrap_or(0)
}

/// The built-in file with this SHA-256, if there is one.
pub fn by_sha(sha: &str) -> Option<&'static str> {
    SUMS.lines().filter_map(|l| l.split_once("  ")).find(|(h, n)| *h == sha && files().any(|(f, _)| f == n)).map(|(_, n)| n)
}

pub fn sha256_hex(d: &[u8]) -> String {
    Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()
}

/// Unpacks a built-in file and checks its SHA-256. Any mismatch is an error, never a warning.
pub fn get(name: &str) -> anyhow::Result<Vec<u8>> {
    let out = if let Some((_, base, patch)) = DERIVED.iter().find(|(n, _, _)| *n == name) {
        let mut out = get(base)?;
        apply_patch(&mut out, &get(patch)?).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        out
    } else if let Some((_, from, off)) = SLICES.iter().find(|(n, _, _)| *n == name) {
        let all = get(from)?;
        let end = off + size(name) as usize;
        anyhow::ensure!(size(name) > 0 && end <= all.len(), "{name} is out of range in {from}");
        all[*off..end].to_vec()
    } else {
        let (_, z) = files()
            .find(|(n, _)| *n == name)
            .ok_or_else(|| anyhow::anyhow!("{name} is not in this build"))?;
        let mut out = Vec::new();
        ruzstd::decoding::StreamingDecoder::new(&mut &z[..])
            .map_err(|e| anyhow::anyhow!("{name}: {e}"))?
            .read_to_end(&mut out)?;
        out
    };
    let want = SUMS
        .lines()
        .find_map(|l| l.split_once("  ").filter(|(_, n)| *n == name).map(|(h, _)| h))
        .ok_or_else(|| anyhow::anyhow!("{name} has no checksum"))?;
    let got = sha256_hex(&out);
    anyhow::ensure!(got == want, "{name} is damaged (SHA-256 {got}, expected {want})");
    Ok(out)
}

/// "CUP1", then (offset BE32, length BE32, bytes) records.
fn apply_patch(img: &mut [u8], p: &[u8]) -> Result<(), String> {
    let mut r = p.strip_prefix(b"CUP1").ok_or("not a patch")?;
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
    while !r.is_empty() {
        if r.len() < 8 {
            return Err("patch cut short".into());
        }
        let (off, len) = (be(&r[..4]), be(&r[4..8]));
        r = &r[8..];
        if r.len() < len || off.checked_add(len).is_none_or(|e| e > img.len()) {
            return Err("patch out of range".into());
        }
        img[off..off + len].copy_from_slice(&r[..len]);
        r = &r[len..];
    }
    Ok(())
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The OS with our hook, then the add-in menu on the drive.
    Jailbreak,
    /// CASIO's own OS, unmodified.
    Restore,
    /// Model 875 whose OS can't read its storage any more ("File System ERROR"): blanks the storage, then
    /// writes CASIO's own OS of the same version (src/recover.rs). Every file on it is lost.
    Recover875,
}

impl Action {
    pub fn tag(self) -> &'static str {
        match self {
            Action::Jailbreak => "jailbreak",
            Action::Restore => "restore",
            Action::Recover875 => "recover-875",
        }
    }
    pub fn from_tag(s: &str) -> Option<Action> {
        match s {
            "jailbreak" => Some(Action::Jailbreak),
            "restore" => Some(Action::Restore),
            "recover-875" => Some(Action::Recover875),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Action::Jailbreak => "Jailbreak",
            Action::Restore => "Restore stock OS",
            Action::Recover875 => "Erase and restore",
        }
    }
}

/// What gets installed on a given calc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kit {
    /// New display. Patched stock 02.20 + the clean menu (menu-clean). Any starting version.
    M876,
    /// Old display on 02.00.0202 / 02.00.2202. Patched stock 02.00 + the same clean menu.
    M875,
    /// Old display on 02.10 or 02.20, where CASIO's own update took it: CASIO's 02.20, one image for every model (the
    /// 876's with the ID of an 875), + the same hook and menu. It never goes back to 02.00. FL74 ran it on their 875:
    /// jailbreak, menu, CG100+, DOOM, Restore, jailbreak again (0.5.12 and 0.5.14, 8 and 10 Dec 2026).
    M875Os220,
}

impl Kit {
    pub const ALL: [Kit; 3] = [Kit::M876, Kit::M875, Kit::M875Os220];
    /// Which kit an image name (Event::Image) belongs to.
    pub fn from_image(name: &str) -> Option<Kit> {
        Kit::ALL.into_iter().find(|k| k.image() == name || k.stock_image() == Some(name) || k.storage_image() == Some(name))
    }
    /// For the helper's "done" line: model() alone can't tell the two 875 kits apart.
    pub fn tag(self) -> &'static str {
        match self {
            Kit::M876 => "876",
            Kit::M875 => "875",
            Kit::M875Os220 => "875-02.20",
        }
    }
    /// Anything unknown is an 876, as before there were two kits for the 875.
    pub fn from_tag(s: &str) -> Kit {
        Kit::ALL.into_iter().find(|k| k.tag() == s).unwrap_or(Kit::M876)
    }
    /// The older screen: CG100+ is experimental there.
    pub fn is_875(self) -> bool {
        self != Kit::M876
    }
    pub fn image(self) -> &'static str {
        match self {
            Kit::M876 => "os-2.20-cu-876.bin",
            Kit::M875 => "os-2.00-cu-875.bin",
            Kit::M875Os220 => "os-2.20-cu-875.bin",
        }
    }
    /// CASIO's unmodified OS for this model, if one is proven byte for byte (tools/prove-stock.sh).
    /// None means Restore refuses this model. Never point this at an image that isn't proven.
    pub fn stock_image(self) -> Option<&'static str> {
        match self {
            Kit::M876 => Some("os-2.20-stock-876.bin"),
            Kit::M875 => Some("os-2.00-stock-875.bin"),
            // CASIO's own 02.20 as its updater carries it, stamped 875 (size and CRC-32 compared, 8 Dec 2026, FL74).
            Kit::M875Os220 => Some("os-2.20-stock-875.bin"),
        }
    }
    /// The jailbreak OS with 15 MB of storage. Only 02.20 has the patch; the 875's runs on a real one (27 Dec 2026).
    pub fn storage_image(self) -> Option<&'static str> {
        match self {
            Kit::M876 => Some("os-2.20-cu-876-storage.bin"),
            Kit::M875Os220 => Some("os-2.20-cu-875-storage.bin"),
            Kit::M875 => None,
        }
    }
    pub fn image_for(self, a: Action) -> Result<&'static str, String> {
        match a {
            Action::Jailbreak => Ok(self.image()),
            Action::Restore => self.stock_image().ok_or_else(|| {
                format!("There's no proven stock OS for model {} in this app yet, so it can't restore it. Nothing was written.", self.model())
            }),
            Action::Recover875 if self == Kit::M875 => Ok("os-2.00-stock-875.bin"),
            Action::Recover875 if self == Kit::M875Os220 => Ok("os-2.20-stock-875.bin"),
            Action::Recover875 => Err("Erase and restore is only for model 875. Nothing was written.".into()),
        }
    }
    pub fn model(self) -> &'static str {
        match self {
            Kit::M876 => "876",
            Kit::M875 | Kit::M875Os220 => "875",
        }
    }
    pub fn menu_bin(self) -> &'static str {
        match self {
            Kit::M876 => "menu-876.bin",
            Kit::M875 | Kit::M875Os220 => "menu-875.bin",
        }
    }
    pub fn os_label(self) -> &'static str {
        match self {
            Kit::M876 | Kit::M875Os220 => "02.20",
            Kit::M875 => "02.00",
        }
    }
}

/// The only place the model/version rule lives, for Jailbreak and Restore alike. Err = why not, and
/// what to post in the server's bugs channel.
pub fn pick(model: &[u8], ver: Option<&str>) -> Result<Kit, String> {
    let ask = |what: String| {
        format!(
            "{what} Nothing was written. Post \"Model {}, {}\" in the server's bugs channel, with your bootcode date if you know it.",
            crate::proto::show(&model[..3]),
            ver.unwrap_or("no version")
        )
    };
    match &model[..3] {
        b"876" => Ok(Kit::M876),
        b"875" => match ver {
            Some(v) if v.starts_with("02.00.0202") || v.starts_with("02.00.2202") => Ok(Kit::M875),
            // CASIO's updater takes an 875 on 02.10 to this same 02.20. A 02.10 image has never run on one: none is written.
            Some(v) if ["02.10.0202", "02.10.2202", "02.20.0202", "02.20.2202"].iter().any(|x| v.starts_with(x)) => Ok(Kit::M875Os220),
            Some(v) => Err(ask(format!("Model 875 on {v} isn't supported yet. Casio's own 02.00, 02.10 and 02.20 are."))),
            None => Err(ask("Model 875 didn't report its OS version, so it can't be checked.".into())),
        },
        b"877" => Err(ask("Model 877 isn't supported yet.".into())),
        m => Err(ask(format!("Unknown model {}.", crate::proto::show(m)))),
    }
}

/// A model 875 that reports no OS version: its write was cut off, or an earlier try left the flasher running (which
/// skips device info). `pick` alone would refuse it for good, and a cut-off 875 could never get an OS again. What the
/// flasher finds in its flash decides instead: no OS that starts, or CASIO's 02.00.0000 (what 02.00.0202 and
/// 02.00.2202 have there; the 02.00.0212 and 02.10 have other text), or its 02.20.0000. Anything else is still refused.
/// With no OS at all it gets 02.20: that is what a cut-off 15 MB write was putting on it, and the only one with
/// a 15 MB image.
pub fn pick_silent_875(no_os: bool, is_0200: bool, is_0220: bool) -> Result<Kit, String> {
    if is_0220 || no_os {
        Ok(Kit::M875Os220)
    } else if is_0200 {
        Ok(Kit::M875)
    } else {
        pick(b"875", None)
    }
}

/// An add-in the Apps step can copy. Every file goes to the drive's root under its payload name.
pub struct App {
    pub key: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub credit: &'static str,
    /// The original's project page ("" for our own).
    pub page: &'static str,
    pub files: &'static [&'static str],
    /// Built for the CG100 but not yet played on one.
    pub beta: bool,
}

/// Games and other apps. CG100+ isn't one of them: it has its own section (src/cgplus.rs).
pub const APPS: &[App] = &[
    App {
        key: "doom",
        label: "DOOM",
        desc: "The shareware episode of DOOM.",
        credit: "DOOM: id Software. CGDoom: MPoupe and Lephenixnoir. CG100 port: Casio Unlocked.",
        page: "",
        files: &["CGDoom.g3a", "DOOM1.WAD"],
        beta: false,
    },
    App {
        key: "badapple",
        label: "Bad Apple",
        desc: "The first 20 seconds of the Bad Apple!! video.",
        credit: "Bad Apple!!: ZUN, Alstroemeria Records, video by Anira. Player: Casio Unlocked.",
        page: "",
        files: &["BadApple.g3a", "BADAPPLE.BIN"],
        beta: false,
    },
    App {
        key: "nesizm",
        label: "NESizm",
        desc: "NES emulator. Bring your own .nes games, with short names.",
        credit: "NESizm: Tim Williamson (tswilliamson), MIT licence. CG100 port: xamero.",
        page: "https://github.com/tswilliamson/nesizm",
        files: &["NESizm.g3a"],
        beta: false,
    },
    App {
        key: "prizoop",
        label: "Prizoop",
        desc: "Game Boy and Game Boy Color emulator. Bring your own games.",
        credit: "Prizoop: Tim Williamson (tswilliamson), MIT licence. CG100 port: xamero.",
        page: "https://github.com/tswilliamson/prizoop",
        files: &["Prizoop.g3a"],
        beta: false,
    },
    App {
        key: "abyss",
        label: "Abyss",
        desc: "Trivia where the rarest right answer wins. After Krillion.",
        credit: "Abyss: ~TanksForDying, GPL-2.0. Word data CC BY-SA 4.0.",
        page: "https://github.com/TheoPetreanu/abyss-cg100",
        files: &["Abyss.g3a", "ABYSS.DAT"],
        beta: false,
    },
    App {
        key: "pips",
        label: "Pips",
        desc: "Dice roguelike. Score hands, collect charms, beat 8 antes.",
        credit: "Pips: Casio Unlocked.",
        page: "",
        files: &["Pips.g3a"],
        beta: false,
    },
    App {
        key: "duet",
        label: "Duet",
        desc: "Spin two dots around a circle past falling blocks.",
        credit: "Duet: Yatis and Lephenixnoir. CG100 port: Casio Unlocked.",
        page: "",
        files: &["Duet.g3a"],
        beta: true,
    },
    App {
        key: "maverick",
        label: "Maverick Bird",
        desc: "Flap through the gaps, with a trial every 6 walls.",
        credit: "Maverick Bird: Lephenixnoir, after Terry Cavanagh. CG100 port: Casio Unlocked.",
        page: "",
        files: &["Maverick.g3a"],
        beta: true,
    },
    App {
        key: "momento",
        label: "Momento",
        desc: "A platformer of short, tricky levels.",
        credit: "Momento: KikooDX. CG100 port: Casio Unlocked.",
        page: "",
        files: &["MOMENTO.g3a"],
        beta: true,
    },
    App {
        key: "dcge",
        label: "DCGE",
        desc: "Dumb Clicker Goto Edition: press SHIFT, a lot.",
        credit: "Dumb Clicker Goto Edition: KikooDX. CG100 port: Casio Unlocked.",
        page: "",
        files: &["DCGE.g3a"],
        beta: true,
    },
    App {
        key: "protomine",
        label: "ProtoMine",
        desc: "Dig right to keep ahead of the screen, and mine gold.",
        credit: "ProtoMine: KikooDX. CG100 port: Casio Unlocked.",
        page: "",
        files: &["ProtoMin.g3a"],
        beta: true,
    },
    // The part first: a copy that is cut off leaves no eActivity without it.
    App {
        key: "eactivity",
        label: "eActivity",
        desc: "Pages with text, sums, pictures and live graphs. Uses CG100+'s settings.",
        credit: "eActivity: Kin1009, built on CG100+ by Casio Unlocked.",
        page: "",
        files: &[EACT_PART, "EACT.g3a"],
        beta: true,
    },
];

/// CG100+'s settings file. Never in a payload, so copying never touches it.
pub const CG100P_CFG: &str = "CG100P.CFG";

/// SHA-256 of the old 1.0 menus we know (the first 875 kit's, and an early 02.20 one). Apps crash under them.
const OLD_MENUS: &[&str] = &[
    "35504b8f2f21483ff6e8cb710f901312930fdbf87b32f2039002731587e24ff4", // the first 875 kit's menu
    "0e2c7cd6799268d77c362efe907b755739fb324d6f8d88ccd8bd9f78f62e5b00", // the early 02.20 menu
];

/// SHA-256 of the loaders earlier versions of this app installed, and Criftal's flash3 test loader. This build's takes
/// their place (after the OS write, when the list's "os" names them: packaging/cgplus/os.json, which has the same ones).
/// Any other mpm.bin is left alone.
const OUR_OLD_LOADERS: &[&str] = &[
    "dc13e34999eacf2bb8788b1c164c3357661acf596816260be86085db4a9202ef", // 0.5.11, 0.5.12
    "b671a5c13c34298d80459aac68fc920579cca2016138a160a8550fc8eed72612", // 0.5.13 to 0.5.17
    "8abb9382580594a273cd1152d5868e91f1a2acc740c70b71e266cd23f61892fa", // 15 Dec test build
    "5905bab3b6c497e789fc92450b20009af784fb83d749476c5620d49468bb9f83", // 1.0.0 dev (v1hooks loader, 17 Dec)
    "69905fcbb1a09819a84f5ebbd3d4ea04bb4de6ac0e6e411c503f71a7217ac1d2", // 1.0.0 dev (18 Dec)
    "13fb9c9deb234d1ba63077114c02e214409af98d34bb59924f45b69125c1ff94", // 1.0.0, 1.0.1, 1.0.2
    "de56ad22cf31702c11e5d971d3391e1e2ad309fd5f0319988624fe3ecbff9aab", // flash3 test (Criftal, 16 Dec)
];

/// Is this one of our own older loaders (which Add apps brings up to date)?
pub fn old_loader(file: &[u8]) -> bool {
    old_loader_in(file, OUR_OLD_LOADERS)
}

pub fn old_loader_in(file: &[u8], list: &[&str]) -> bool {
    list.contains(&sha256_hex(file).as_str())
}

/// For the selftest: the list itself.
pub fn old_loaders() -> &'static [&'static str] {
    OUR_OLD_LOADERS
}

/// What the add-in menu on a drive is, from its mpm.bin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Menu {
    /// No mpm.bin: not jailbroken, or the menu was deleted.
    Missing,
    /// An old 1.0 menu (the first 875 kit): CG100+ and DOOM crash under it.
    Old,
    /// Anything else (our menu, or any other).
    Ok,
}

pub fn menu_kind(file: Option<&[u8]>) -> Menu {
    match file {
        None => Menu::Missing,
        Some(d) if OLD_MENUS.contains(&sha256_hex(d).as_str()) => Menu::Old,
        Some(_) => Menu::Ok,
    }
}
