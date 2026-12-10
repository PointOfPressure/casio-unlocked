//! Files built into the binary (zstd, see tools/pack-payload.sh), checked against payload/SHA256SUMS.

use sha2::{Digest, Sha256};
use std::io::Read;

macro_rules! zst {
    ($name:literal) => {
        ($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/", $name, ".zst")).as_slice())
    };
}

const FILES: &[(&str, &[u8])] = &[
    zst!("flasher-bfd.bin"),
    zst!("os-pair.bin"),
    zst!("menu-876.bin"),
    zst!("menu-875.bin"),
    zst!("CGOS.g3a"),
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
    zst!("os-2.20-stock-876.bin.patch"),
    zst!("os-2.00-stock-875.bin.patch"),
    zst!("os-2.20-cu-876-storage.bin.patch"),
    zst!("os-2.20-cu-875.bin.patch"),
];

/// Files cut out of a built-in file: (name, container, offset). Length comes from SIZES. Both OS images
/// share one stream because they share most of their bytes (tools/pack-payload.sh).
const SLICES: &[(&str, &str, usize)] = &[
    ("os-2.20-cu-876.bin", "os-pair.bin", 0),
    ("os-2.00-cu-875.bin", "os-pair.bin", 11927552),
];

/// Files built at run time from a built-in file and a patch (tools/mkpatch.py). The result is checked
/// against payload/SHA256SUMS like every other file, so a wrong base or patch can't get through.
/// The stock images are CASIO's OS (tools/prove-stock.sh): the jailbreak image with our hook undone.
/// The 02.20 images for model 875 are the 876 ones with the model ID at 0xB5FE80 set to 875: CASIO's
/// checksum doesn't cover it and the calc's own ID is copied over it before any write (check_before_write).
const DERIVED: &[(&str, &str, &str)] = &[
    ("os-2.20-stock-876.bin", "os-2.20-cu-876.bin", "os-2.20-stock-876.bin.patch"),
    ("os-2.00-stock-875.bin", "os-2.00-cu-875.bin", "os-2.00-stock-875.bin.patch"),
    // The storage unlock: the jailbreak image with tools/make-storage-patch.py run on it (142 blocks, 119
    // of them files). tools/prove-storage.py compares it with the image tested on a calculator.
    ("os-2.20-cu-876-storage.bin", "os-2.20-cu-876.bin", "os-2.20-cu-876-storage.bin.patch"),
    ("os-2.20-cu-875.bin", "os-2.20-cu-876.bin", "os-2.20-cu-875.bin.patch"),
    ("os-2.20-stock-875.bin", "os-2.20-cu-875.bin", "os-2.20-stock-876.bin.patch"),
];

const SUMS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/SHA256SUMS"));
/// Unpacked size of each built-in file, so the Apps step can add up a selection without unpacking it.
const SIZES: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/SIZES"));

/// Which CG100+ build is inside: "<cg100-addins main commit> <YYYY-MM-DD>" (tools/pack-payload.sh, from
/// ref/apps/BUILD, which ~/dev/cg100/refresh-installer.sh writes).
const CGOS_INFO: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/CGOS.info"));

/// "1 Dec 2026, build 78f4dc8" for the screens.
pub fn cgos_build() -> String {
    let mut it = CGOS_INFO.split_whitespace();
    let (hash, date) = (it.next().unwrap_or("?"), it.next().unwrap_or(""));
    let d: Vec<&str> = date.split('-').collect();
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match (d.first(), d.get(1).and_then(|m| m.parse::<usize>().ok()), d.get(2).and_then(|x| x.parse::<u32>().ok())) {
        (Some(y), Some(m @ 1..=12), Some(day)) => format!("{day} {} {y}, build {hash}", MON[m - 1]),
        _ => format!("build {hash}"),
    }
}

/// Unpacked size in bytes. The selftest checks it against the unpacked file.
pub fn size(name: &str) -> u64 {
    SIZES
        .lines()
        .find_map(|l| l.split_once("  ").filter(|(_, n)| *n == name).and_then(|(s, _)| s.parse().ok()))
        .unwrap_or(0)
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
        let (_, z) = FILES
            .iter()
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
}

impl Action {
    pub fn tag(self) -> &'static str {
        match self {
            Action::Jailbreak => "jailbreak",
            Action::Restore => "restore",
        }
    }
    pub fn from_tag(s: &str) -> Option<Action> {
        match s {
            "jailbreak" => Some(Action::Jailbreak),
            "restore" => Some(Action::Restore),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Action::Jailbreak => "Jailbreak",
            Action::Restore => "Restore stock OS",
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
    /// Old display already on 02.20.2202 (CASIO's own update). CASIO's 02.20 as its updater ships it (the 876
    /// kit's image with the model ID set back to 875) + the same hook and menu: it stays on 02.20, never goes
    /// back to 02.00. Run on one real 875: jailbreak, menu, CG100+, DOOM (0.5.12 payload, 8 Dec 2026); Restore,
    /// then jailbreak again, menu and exam-mode lock (0.5.14 payload, 10 Dec 2026).
    M875Os220,
}

impl Kit {
    pub const ALL: [Kit; 3] = [Kit::M876, Kit::M875, Kit::M875Os220];

    pub fn image(self) -> &'static str {
        match self {
            Kit::M876 => "os-2.20-cu-876.bin",
            Kit::M875 => "os-2.00-cu-875.bin",
            Kit::M875Os220 => "os-2.20-cu-875.bin",
        }
    }
    /// CASIO's unmodified OS for this model, if one is proven byte for byte (tools/prove-stock.sh).
    /// None means Restore refuses this model. Never point this at an image that isn't proven.
    /// M875Os220: the 876's proven stock 02.20 with the model ID set to 875. That is CASIO's own 02.20 image
    /// as its updater carries it (one image for every model, stamped 875): same size and CRC-32 as resource
    /// 3070 of "fx-CG100 GRAPH MATH+ fx-1AU GRAPH OS Ver.2.20 Update" (checked 8 Dec 2026, not byte by byte).
    pub fn stock_image(self) -> Option<&'static str> {
        match self {
            Kit::M876 => Some("os-2.20-stock-876.bin"),
            Kit::M875 => Some("os-2.00-stock-875.bin"),
            Kit::M875Os220 => Some("os-2.20-stock-875.bin"),
        }
    }
    /// Which kit an image name (Event::Image) belongs to.
    pub fn from_image(name: &str) -> Option<Kit> {
        Kit::ALL
            .into_iter()
            .find(|k| k.image() == name || k.stock_image() == Some(name) || k.storage_image() == Some(name))
    }
    /// For the helper's "done" line: model() alone can't tell the two 875 kits apart.
    pub fn tag(self) -> &'static str {
        match self {
            Kit::M876 => "876",
            Kit::M875 => "875",
            Kit::M875Os220 => "875-02.20",
        }
    }
    /// The jailbreak OS with 15 MB of storage. Only the 876's 02.20 has the patch.
    pub fn storage_image(self) -> Option<&'static str> {
        (self == Kit::M876).then_some("os-2.20-cu-876-storage.bin")
    }
    /// Anything unknown is 876, as before there were two 875 kits.
    pub fn from_tag(s: &str) -> Kit {
        Kit::ALL.into_iter().find(|k| k.tag() == s).unwrap_or(Kit::M876)
    }
    pub fn image_for(self, a: Action) -> Result<&'static str, String> {
        match a {
            Action::Jailbreak => Ok(self.image()),
            Action::Restore => self.stock_image().ok_or_else(|| {
                format!("There's no proven stock OS for model {} in this app yet, so it can't restore it. Nothing was written.", self.model())
            }),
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
    /// Every kit carries the clean menu. Apps stay off on 875 until they've run on one.
    pub fn apps_supported(self) -> bool {
        self == Kit::M876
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
            // An 875 that CASIO's update took to 02.20 stays on 02.20 (02.00 would be a downgrade). Only the
            // version seen on a real 875; the OS image says 02.20.0000, the rest is the calc's own.
            Some(v) if v.starts_with("02.20.2202") => Ok(Kit::M875Os220),
            // 02.10 on 875: a 02.10 image has never run on an 875 (CG100-KNOWLEDGE 23), so no.
            Some(v) => Err(ask(format!(
                "Model 875 on {v} isn't supported yet. Only 02.00.0202, 02.00.2202 and 02.20.2202 are."
            ))),
            None => Err(ask("Model 875 didn't report its OS version, so it can't be checked.".into())),
        },
        b"877" => Err(ask("Model 877 isn't supported yet.".into())),
        m => Err(ask(format!("Unknown model {}.", crate::proto::show(m)))),
    }
}

/// An add-in the Apps step can copy. Every file goes to the drive's root under its payload name.
pub struct App {
    pub key: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub credit: &'static str,
    /// The original's page on Planète Casio ("" for our own).
    pub page: &'static str,
    pub files: &'static [&'static str],
    /// Built for the CG100 but not yet played on one.
    pub beta: bool,
}

impl App {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| size(f)).sum()
    }
}

/// CG100+ first: it is the main app and the only one ticked by default.
pub const APPS: &[App] = &[
    App {
        key: "cg100plus",
        label: "CG100+",
        desc: "Calculate, Equation, Graph and more, with exact answers.",
        credit: "CG100+: Casio Unlocked.",
        page: "",
        files: &["CGOS.g3a"],
        beta: false,
    },
    App {
        key: "doom",
        label: "DOOM",
        desc: "The shareware episode of DOOM.",
        credit: "DOOM: id Software. CGDoom: MPoupe and Lephenixnoir. CG100 port: Casio Unlocked.",
        page: "https://www.planet-casio.com/Fr/forums/topic16905-1-cgdoom-10-doom-finalement-porte-sur-graph-90e.html",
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
        page: "https://www.planet-casio.com/Fr/programmes/programme4173-1-duet-yatis-lephe-jeux-add-ins.html",
        files: &["Duet.g3a"],
        beta: true,
    },
    App {
        key: "maverick",
        label: "Maverick Bird",
        desc: "Flap through the gaps, with a trial every 6 walls.",
        credit: "Maverick Bird: Lephenixnoir, after Terry Cavanagh. CG100 port: Casio Unlocked.",
        page: "https://www.planet-casio.com/Fr/programmes/programme4268-1-maverick-bird-lephenixnoir-jeux-add-ins.html",
        files: &["Maverick.g3a"],
        beta: true,
    },
    App {
        key: "momento",
        label: "Momento",
        desc: "A platformer of short, tricky levels.",
        credit: "Momento: KikooDX. CG100 port: Casio Unlocked.",
        page: "https://www.planet-casio.com/Fr/programmes/programme4154-1-momento-kikoodx-jeux-actionsport.html",
        files: &["MOMENTO.g3a"],
        beta: true,
    },
    App {
        key: "dcge",
        label: "DCGE",
        desc: "Dumb Clicker Goto Edition: press SHIFT, a lot.",
        credit: "Dumb Clicker Goto Edition: KikooDX. CG100 port: Casio Unlocked.",
        page: "https://www.planet-casio.com/Fr/programmes/programme4137-1-dumb-clicker-goto-edition-kikoodx-jeux-add-ins.html",
        files: &["DCGE.g3a"],
        beta: true,
    },
    App {
        key: "protomine",
        label: "ProtoMine",
        desc: "Dig right to keep ahead of the screen, and mine gold.",
        credit: "ProtoMine: KikooDX. CG100 port: Casio Unlocked.",
        page: "https://www.planet-casio.com/Fr/programmes/programme4157-1-protomine-kikoodx-jeux-add-ins.html",
        files: &["ProtoMin.g3a"],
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
