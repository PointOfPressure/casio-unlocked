//! The Apps step without the window: what's on the drive, how much a selection needs, and the copy.
//! Used by the UI and by the selftest (on a plain folder standing in for the drive).

use crate::files::{self, Entry};
use crate::layout::Layout;
use crate::payload::{self, APPS, Menu};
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
}

/// The drive as those steps see it: its size, which gives the storage layout, and the list of files.
pub fn look_files(root: &Path) -> anyhow::Result<Look> {
    let total = storage::total(root);
    anyhow::ensure!(total > 0, "its size can't be read");
    Ok(Look { free: storage::free(root), menu: Menu::Ok, have: vec![], menu_is: None, total, files: files::scan(root)? })
}

/// Every drive name the Apps step may write.
fn all_names() -> impl Iterator<Item = &'static str> {
    std::iter::once("mpm.bin").chain(APPS.iter().flat_map(|a| a.files.iter().copied()))
}

/// Reads the drive: free space, which menu, which of our files are there and whether they're current.
pub fn look(root: &Path, free: u64) -> Look {
    let on_drive = fs::read(root.join("mpm.bin")).ok();
    let menu = payload::menu_kind(on_drive.as_deref());
    let menu_is = ["menu-876.bin", "menu-875.bin"]
        .into_iter()
        .find(|m| on_drive.as_deref().is_some_and(|d| payload::get(m).is_ok_and(|p| p == d)));
    let mut have = vec![];
    for name in all_names() {
        let Ok(m) = fs::metadata(root.join(name)) else { continue };
        // Only read a file back when its size already matches one of ours.
        let same = name != "mpm.bin"
            && m.len() == payload::size(name)
            && fs::read(root.join(name)).ok().zip(payload::get(name).ok()).is_some_and(|(a, b)| a == b);
        have.push((name, m.len(), same));
    }
    Look { free, menu, have, menu_is, total: 0, files: vec![] }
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

/// (payload name, drive name) pairs: the menu if given, then each picked app's files.
pub fn plan(menu: Option<&'static str>, picked: &[bool]) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<_> = menu.map(|m| (m, "mpm.bin")).into_iter().collect();
    for (a, _) in APPS.iter().zip(picked).filter(|(_, on)| **on) {
        out.extend(a.files.iter().map(|f| (*f, *f)));
    }
    out
}

/// Update CG100+ copies this and nothing else: never CG100P.CFG, the menu or any other file.
pub const UPDATE: &[(&str, &str)] = &[("CGOS.g3a", "CGOS.g3a")];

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
pub fn update(root: &Path, free: u64, progress: &mut dyn FnMut(usize, usize)) -> Result<Updated, Fail> {
    let new = payload::get(UPDATE[0].0).map_err(|e| Fail::Damaged(e.to_string()))?;
    if fs::read(root.join(UPDATE[0].1)).is_ok_and(|d| d == new) {
        return Ok(Updated::Same);
    }
    install(root, free, UPDATE, progress).map(|_| Updated::Copied)
}

#[derive(Debug)]
pub enum Fail {
    /// Refused before anything was written.
    NoSpace { need: u64, free: u64 },
    Damaged(String),
    Io(String),
}

/// Unpacks and checks every file, refuses if they don't fit in `free`, then copies. Nothing is written
/// before the space check passes. Files not in `list` (CG100P.CFG, saves, other add-ins) are never touched.
pub fn install(root: &Path, free: u64, list: &[(&str, &str)], progress: &mut dyn FnMut(usize, usize)) -> Result<(), Fail> {
    let mut files = vec![];
    for &(src, dst) in list {
        let data = payload::get(src).map_err(|e| Fail::Damaged(e.to_string()))?;
        files.push(Copy { name: dst.to_string(), data });
    }
    let need = storage::bytes_needed(root, &files);
    if need > free {
        return Err(Fail::NoSpace { need, free });
    }
    storage::copy_all(root, &files, progress).map_err(|e| Fail::Io(e.to_string()))
}
