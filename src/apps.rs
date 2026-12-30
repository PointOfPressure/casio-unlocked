//! The Apps step without the window: what's on the drive, how much a selection needs, and the copy.
//! Used by the UI and by the selftest (on a plain folder standing in for the drive).

use crate::cgplus;
use crate::files::{self, Entry};
use crate::layout::Layout;
use crate::myfiles::{self, Format};
use crate::notes;
use crate::payload::{self, APPS, Menu};
use crate::storage::{self, Copy};
use std::fs;
use std::path::{Path, PathBuf};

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
    /// A 15 MB storage.
    pub big: bool,
    /// Its mpm.bin is one of our older loaders: Add apps brings it up to date.
    pub old_loader: bool,
    /// Where its CG100+ reads My files (src/myfiles.rs): the folder, or \CUDB\ for one from before 1.0.3.
    pub fmt: Format,
    /// Its "My files" folder: (name, size) of each entry.
    pub myfiles: Vec<(String, u64)>,
    /// CG100+ on it: version, parts, what a cut-off update left (src/cgplus.rs).
    pub plus: cgplus::OnCalc,
    /// What is in its EACT folder (src/notes.rs).
    pub notes: notes::Sizes,
}

/// A drive of this size is the 15 MB storage.
pub fn is_big(total: u64) -> bool {
    Layout::from_drive(total) == Layout::Big
}

/// What an app takes, unpacked.
pub fn app_bytes(i: usize) -> u64 {
    APPS[i].files.iter().map(|f| payload::size(f)).sum()
}

/// The drive as those steps see it: its size, which gives the storage layout, and the list of files.
pub fn look_files(root: &Path) -> anyhow::Result<Look> {
    let total = storage::total(root);
    anyhow::ensure!(total > 0, "its size can't be read");
    Ok(Look { free: storage::free(root), menu: Menu::Ok, have: vec![], menu_is: None, total, files: files::scan(root)?, big: is_big(total), old_loader: false, fmt: Format::Folder, myfiles: vec![], plus: Default::default(), notes: Default::default() })
}

/// Every drive name the Apps step may write.
fn all_names() -> impl Iterator<Item = &'static str> {
    std::iter::once("mpm.bin").chain(APPS.iter().flat_map(|a| a.files.iter().copied()))
}

/// An app's file under the name an older version gave it, its path and size: eActivity's part with or without a dot.
fn old_copy(root: &Path, name: &str) -> Option<(PathBuf, u64)> {
    let p = root.join(cgplus::other_name(name).filter(|_| cgplus::eact_part(name))?);
    let n = fs::metadata(&p).ok()?.len();
    Some((p, n))
}

/// Reads the drive: free space, which menu, which of our files are there and whether they're current.
pub fn look(root: &Path, free: u64) -> Look {
    look_sized(root, free, storage::total(root))
}

/// `look` for a drive of `total` bytes (the selftest's folders stand in for both sizes).
pub fn look_sized(root: &Path, free: u64, total: u64) -> Look {
    let big = is_big(total);
    let on_drive = files::read_drive(&root.join("mpm.bin")).ok();
    let menu = payload::menu_kind(on_drive.as_deref());
    let menu_is = ["menu-876.bin", "menu-875.bin"]
        .into_iter()
        .find(|m| on_drive.as_deref().is_some_and(|d| payload::get(m).is_ok_and(|p| p == d)));
    let mut have = vec![];
    for name in all_names() {
        let Ok(m) = fs::metadata(root.join(name)) else { continue };
        // Only read a file back when its size already matches one of ours.
        let same = name != "mpm.bin" && m.len() == payload::size(name) && files::read_drive(&root.join(name)).ok().zip(payload::get(name).ok()).is_some_and(|(a, b)| a == b);
        have.push((name, m.len(), same));
    }
    // Only an old copy under another name: its room is the new one's (install_all).
    for name in all_names() {
        if have.iter().all(|h| h.0 != name)
            && let Some(m) = old_copy(root, name)
        {
            have.push((name, m.1, false));
        }
    }
    let old_loader = on_drive.as_deref().is_some_and(payload::old_loader);
    let cgos = files::read_drive(&root.join(cgplus::CORE)).ok();
    let fmt = myfiles::format_for(cgos.as_deref());
    let plus = cgplus::read_calc(root, cgos.as_deref(), on_drive.as_deref());
    Look { free, menu, have, menu_is, total, files: vec![], big, old_loader, fmt, myfiles: myfiles::read_drive(root), plus, notes: notes::on_drive(root) }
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

/// eActivity's place in APPS: the notes are nothing without it.
pub fn eactivity() -> usize {
    APPS.iter().position(|a| a.key == "eactivity").expect("eActivity is in APPS")
}

/// The picks a fresh Apps step starts with: none.
pub fn no_picks() -> Vec<bool> {
    vec![false; APPS.len()]
}

/// (payload name, drive name) pairs: the menu if given, then each picked app's files.
pub fn plan(menu: Option<&'static str>, picked: &[bool]) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<_> = menu.map(|m| (m, "mpm.bin")).into_iter().collect();
    for (a, _) in APPS.iter().zip(picked).filter(|(_, on)| **on) {
        out.extend(a.files.iter().map(|f| (*f, *f)));
    }
    out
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

/// What a copy did beside the apps.
#[derive(Debug, Default, PartialEq)]
pub struct Did {
    /// My files copied (ones already there are left out).
    pub mine: usize,
    /// Files of the notes written, and pages that stayed because they aren't as this app put them there.
    pub notes: usize,
    pub kept: Vec<String>,
}

/// The apps, then the person's own files (into "My files", or \CUDB\ for a CG100+ from before 1.0.3, as the
/// items were converted: src/myfiles.rs), with one space check for both before anything is written. Returns how
/// many of the files were copied (ones already there are left out).
pub fn install_all(root: &Path, free: u64, list: &[(&str, &str)], mine: &[crate::cudb::Item], progress: &mut dyn FnMut(usize, usize)) -> Result<usize, Fail> {
    install_with(root, free, list, mine, &[], progress).map(|d| d.mine)
}

/// `install_all` with the notes of the ticked subjects (src/notes.rs) after the apps, in the same space check.
pub fn install_with(root: &Path, mut free: u64, list: &[(&str, &str)], mine: &[crate::cudb::Item], pages: &[bool], progress: &mut dyn FnMut(usize, usize)) -> Result<Did, Fail> {
    use crate::cudb;
    let pages = notes::plan(root, pages).map_err(|e| Fail::Io(e.to_string()))?;
    let folder = mine.first().is_some_and(|i| !i.name.is_empty());
    let mine_need = match (mine.is_empty(), folder) {
        (true, _) => 0,
        (false, true) => myfiles::need(root, &myfiles::plan(root, mine).map_err(Fail::Refused)?),
        (false, false) => cudb::need(root, &cudb::plan(&cudb::read_drive(root), mine).map_err(Fail::Refused)?),
    };
    let mut files = vec![];
    for &(src, dst) in list {
        let data = payload::get(src).map_err(|e| Fail::Damaged(e.to_string()))?;
        files.push(Copy { name: dst.to_string(), data });
    }
    let apps_need = storage::bytes_needed(root, &files);
    let need = apps_need + pages.need;
    // Old copies under another name go once the new files were read back, or first when both don't fit.
    let mut old: Vec<_> = list.iter().filter_map(|f| old_copy(root, f.1)).collect();
    let gone = |old: &[(PathBuf, u64)]| old.iter().try_for_each(|o| fs::remove_file(&o.0)).map_err(|e| Fail::Io(e.to_string()));
    if need + mine_need > free {
        let back = old.iter().map(|o| storage::extra("", o.1, None)).sum::<u64>();
        if need + mine_need > free + back + pages.back {
            return Err(Fail::NoSpace { need: (need + mine_need).saturating_sub(back + pages.back), free });
        }
        gone(&old)?;
        old.clear();
        free += back;
    }
    let copied = if pages.put.is_empty() {
        storage::copy_all(root, &files, progress)
    } else {
        // One bar for the apps and the pages: by bytes, not by files.
        let upto: Vec<usize> = files.iter().scan(0, |n, f| { *n += f.data.len(); Some(*n) }).collect();
        let (apps, all) = (upto.last().copied().unwrap_or(0), notes::steps(&pages));
        storage::copy_all(root, &files, &mut |n, _| progress(upto[n - 1], apps + all)).and_then(|_| {
            notes::install(root, free.saturating_sub(apps_need), &pages, &mut |n| progress(apps + n, apps + all)).map_err(anyhow::Error::msg)
        })
    };
    copied.map_err(|e| Fail::Io(e.to_string()))?;
    if pages.put.is_empty() {
        notes::install(root, free, &pages, &mut |_| {}).map_err(Fail::Io)?;
    }
    gone(&old)?;
    let did = Did { mine: 0, notes: pages.put.len(), kept: pages.kept };
    if mine.is_empty() {
        return Ok(did);
    }
    let left = (free + pages.back).saturating_sub(need);
    let r = if folder { myfiles::install(root, left, mine, progress) } else { cudb::install(root, left, mine, progress) };
    match r {
        Ok(mine) => Ok(Did { mine, ..did }),
        Err(cudb::Fail::NoSpace { need, free }) => Err(Fail::NoSpace { need, free }),
        Err(cudb::Fail::Refused(e)) => Err(Fail::Refused(e)),
        Err(cudb::Fail::Io(e)) => Err(Fail::Io(e)),
    }
}
