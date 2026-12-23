//! The Apps step without the window: what's on the drive, how much a selection needs, and the copy.
//! Used by the UI and by the selftest (on a plain folder standing in for the drive).

use crate::files::{self, Entry};
use crate::layout::Layout;
use crate::payload::{self, APPS, Kit, Menu};
use crate::storage::{self, Copy};
use std::fs;
use std::path::Path;

/// The drive as the Apps step sees it, read once when it shows up.
#[derive(Clone, Debug)]
pub struct Look {
    pub free: u64,
    pub menu: Menu,
    /// (drive name, its size, same bytes as ours) for each app file and mpm.bin already there.
    pub have: Vec<(&'static str, u64, bool)>,
    /// The payload the drive's mpm.bin equals, if any (menu-876.bin or menu-875.bin).
    pub menu_is: Option<&'static str>,
    /// The drive's size and everything on it, for the steps that save the files and put them back.
    pub total: u64,
    pub files: Vec<Entry>,
    /// CG100+ goes on with giac (`giac`, `cgos_src`).
    pub big: bool,
    /// Its mpm.bin is one of our older loaders: Add apps brings it up to date.
    pub old_loader: bool,
}

/// Which CG100+ goes on a drive: the one with giac on a 15 MB storage (4.7 MB, it runs from flash under this
/// build's loader), the normal one everywhere else.
pub fn cgos_src(big: bool) -> &'static str {
    if big { "CGOS-giac.g3a" } else { "CGOS.g3a" }
}

/// A drive of this size is the 15 MB storage.
pub fn is_big(total: u64) -> bool {
    Layout::from_drive(total) == Layout::Big
}

/// Does this drive take the CG100+ with giac? It needs the 15 MB storage of an 876. An 875 always gets the normal
/// one, whatever its storage. With no model known (Add apps, Update), only a drive that already has the big one.
pub fn giac(root: &Path, total: u64, kit: Option<Kit>) -> bool {
    is_big(total)
        && match kit {
            Some(k) => k == Kit::M876,
            None => fs::metadata(root.join("CGOS.g3a")).is_ok_and(|m| m.len() > 2 << 20),
        }
}

/// The payload file that goes to this drive name.
fn src_of(dst: &'static str, big: bool) -> &'static str {
    if dst == "CGOS.g3a" { cgos_src(big) } else { dst }
}

/// What an app takes, unpacked, for a drive of this kind.
pub fn app_bytes(i: usize, big: bool) -> u64 {
    APPS[i].files.iter().map(|f| payload::size(src_of(f, big))).sum()
}

/// The drive as those steps see it: its size, which gives the storage layout, and the list of files.
pub fn look_files(root: &Path) -> anyhow::Result<Look> {
    let total = storage::total(root);
    anyhow::ensure!(total > 0, "its size can't be read");
    Ok(Look { free: storage::free(root), menu: Menu::Ok, have: vec![], menu_is: None, total, files: files::scan(root)?, big: false, old_loader: false })
}

/// Every drive name the Apps step may write.
fn all_names() -> impl Iterator<Item = &'static str> {
    std::iter::once("mpm.bin").chain(APPS.iter().flat_map(|a| a.files.iter().copied()))
}

/// Reads the drive: free space, which menu, which of our files are there and whether they're current.
pub fn look(root: &Path, free: u64) -> Look {
    look_for(root, free, storage::total(root), None)
}

/// `look` for a drive of `total` bytes (the selftest's folders stand in for both sizes) and a model, if known.
pub fn look_for(root: &Path, free: u64, total: u64, kit: Option<Kit>) -> Look {
    let big = giac(root, total, kit);
    let on_drive = fs::read(root.join("mpm.bin")).ok();
    let menu = payload::menu_kind(on_drive.as_deref());
    let menu_is = ["menu-876.bin", "menu-875.bin"]
        .into_iter()
        .find(|m| on_drive.as_deref().is_some_and(|d| payload::get(m).is_ok_and(|p| p == d)));
    let mut have = vec![];
    for name in all_names() {
        let Ok(m) = fs::metadata(root.join(name)) else { continue };
        // Only read a file back when its size already matches one of ours.
        let src = src_of(name, big);
        let same = name != "mpm.bin"
            && m.len() == payload::size(src)
            && fs::read(root.join(name)).ok().zip(payload::get(src).ok()).is_some_and(|(a, b)| a == b);
        have.push((name, m.len(), same));
    }
    let old_loader = on_drive.as_deref().is_some_and(payload::old_loader);
    Look { free, menu, have, menu_is, total, files: vec![], big, old_loader }
}

impl Look {
    pub fn layout(&self) -> Layout {
        Layout::from_drive(self.total)
    }
    pub fn count(&self) -> usize {
        self.files.iter().filter(|e| !e.dir).count()
    }
    pub fn used(&self) -> u64 {
        files::need(&self.files)
    }
    fn old(&self, name: &str) -> Option<(u64, bool)> {
        self.have.iter().find(|(n, _, _)| *n == name).map(|&(_, s, same)| (s, same))
    }
    /// An app whose files are all on the drive already, byte for byte.
    pub fn installed(&self, i: usize) -> bool {
        APPS[i].files.iter().all(|f| self.old(f).is_some_and(|(_, same)| same))
    }
    /// Bytes the copy will take, from sizes only. The copy itself checks again with the real bytes.
    pub fn need(&self, list: &[(&'static str, &'static str)]) -> u64 {
        list.iter()
            .map(|&(src, dst)| match self.old(dst) {
                Some((_, true)) => 0,
                Some(_) if dst == "mpm.bin" && self.menu_is == Some(src) => 0,
                old => storage::extra(dst, payload::size(src), old.map(|o| o.0)),
            })
            .sum()
    }
}

/// The picks a fresh Apps step starts with: CG100+ only, when apps can run at all.
pub fn default_picks(supported: bool) -> Vec<bool> {
    (0..APPS.len()).map(|i| supported && i == 0).collect()
}

/// (payload name, drive name) pairs: the menu if given, then each picked app's files. `big`: a 15 MB storage.
pub fn plan(menu: Option<&'static str>, picked: &[bool], big: bool) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<_> = menu.map(|m| (m, "mpm.bin")).into_iter().collect();
    for (a, _) in APPS.iter().zip(picked).filter(|(_, on)| **on) {
        out.extend(a.files.iter().map(|f| (src_of(f, big), *f)));
    }
    out
}

/// Update CG100+ copies this and nothing else: never CG100P.CFG, the menu or any other file.
pub const UPDATE: &[(&str, &str)] = &[("CGOS.g3a", "CGOS.g3a")];
/// The same on a 15 MB storage: the CG100+ with giac, under the same name.
pub const UPDATE_BIG: &[(&str, &str)] = &[("CGOS-giac.g3a", "CGOS.g3a")];

pub fn update_list(big: bool) -> &'static [(&'static str, &'static str)] {
    if big { UPDATE_BIG } else { UPDATE }
}

/// Index of CG100+ in APPS.
pub const CGOS: usize = 0;

#[derive(Debug, PartialEq)]
pub enum Updated {
    /// The calculator already had this CG100+, byte for byte: nothing written.
    Same,
    Copied,
}

/// Update CG100+ in USB Flash mode: `install` with only CGOS.g3a. The space check counts the old
/// CGOS.g3a's clusters as freed (it's overwritten).
pub fn update(root: &Path, free: u64, big: bool, progress: &mut dyn FnMut(usize, usize)) -> Result<Updated, Fail> {
    let list = update_list(big);
    let new = payload::get(list[0].0).map_err(|e| Fail::Damaged(e.to_string()))?;
    if fs::read(root.join(list[0].1)).is_ok_and(|d| d == new) {
        return Ok(Updated::Same);
    }
    install(root, free, list, progress).map(|_| Updated::Copied)
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    /// Refused before anything was written.
    NoSpace { need: u64, free: u64 },
    Damaged(String),
    Io(String),
    /// My files can't go (a newer index, 200 files...): refused before anything was written.
    Refused(String),
}

/// Unpacks and checks every file, refuses if they don't fit in `free`, then copies. Nothing is written
/// before the space check passes. Files not in `list` (CG100P.CFG, saves, other add-ins) are never touched.
pub fn install(root: &Path, free: u64, list: &[(&str, &str)], progress: &mut dyn FnMut(usize, usize)) -> Result<(), Fail> {
    install_all(root, free, list, &[], progress).map(|_| ())
}

/// The apps, then the person's own files into \CUDB\ (src/cudb.rs), with one space check for both before
/// anything is written. Returns how many of the files were copied (ones already there are left out).
pub fn install_all(root: &Path, free: u64, list: &[(&str, &str)], mine: &[crate::cudb::Item], progress: &mut dyn FnMut(usize, usize)) -> Result<usize, Fail> {
    use crate::cudb;
    let plan = if mine.is_empty() { None } else { Some(cudb::plan(&cudb::read_drive(root), mine).map_err(Fail::Refused)?) };
    let mine_need = plan.as_ref().map_or(0, |p| cudb::need(root, p));
    let mut files = vec![];
    for &(src, dst) in list {
        let data = payload::get(src).map_err(|e| Fail::Damaged(e.to_string()))?;
        files.push(Copy { name: dst.to_string(), data });
    }
    let need = storage::bytes_needed(root, &files);
    if need + mine_need > free {
        return Err(Fail::NoSpace { need: need + mine_need, free });
    }
    storage::copy_all(root, &files, progress).map_err(|e| Fail::Io(e.to_string()))?;
    if plan.is_none() {
        return Ok(0);
    }
    match cudb::install(root, free - need, mine, progress) {
        Ok(n) => Ok(n),
        Err(cudb::Fail::NoSpace { need, free }) => Err(Fail::NoSpace { need, free }),
        Err(cudb::Fail::Refused(e)) => Err(Fail::Refused(e)),
        Err(cudb::Fail::Io(e)) => Err(Fail::Io(e)),
    }
}
