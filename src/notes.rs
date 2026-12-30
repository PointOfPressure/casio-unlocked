//! CG100+'s notes as eActivity pages (.g4e), for the calculator's EACT folder: which there are, how much room they take,
//! and the copy. The pages are one file in payload/ (tools/pack-notes.py), made by cg100-plus' cgos/tools/allnotes.py.
//!
//! They are the person's to change: eActivity saves into the same file. So a page on the calculator is only written over, or
//! taken away when a later version has none of that name, if it is still as this app put it there. RECORD on the drive says what
//! that was. Any other page stays, and the window says which.

use crate::storage;
use crate::{files, log, payload};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

/// eActivity's folder on the drive.
pub const DIR: &str = "EACT";
/// In the drive's root: a short hash of every page this app put there and of its path.
pub const RECORD: &str = "CGNOTES.INF";
const HEAD: &str = "CG100+ notes 1";
/// The Notes app's own folder has most of the pages, so its folders have a tick each.
const SPLIT: &str = "NOTES";
const TITLE: &str = "TITLE.TXT";

pub struct Page {
    /// From EACT on: "CHEM/01INFRAR.G4E", "VNMATH/L10/TITLE.TXT".
    pub path: String,
    pub data: Vec<u8>,
}

/// One tick: a subject.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    /// Its folder: "CHEM", "NOTES/MATHS".
    pub id: String,
    pub title: String,
    pub pages: usize,
    /// What it takes on an empty drive.
    pub room: u64,
}

pub struct Pack {
    pub pages: Vec<Page>,
    pub units: Vec<Unit>,
}

/// Files in EACT: path in capitals, size.
pub type Sizes = BTreeMap<String, u64>;

fn read_pack(d: &[u8]) -> Option<Vec<Page>> {
    let mut r = d.strip_prefix(b"CUN1")?;
    let mut out = vec![];
    let mut take = |n: usize| {
        let (a, b) = r.split_at_checked(n)?;
        r = b;
        Some(a)
    };
    while let Some(n) = take(1) {
        let path = String::from_utf8(take(n[0] as usize)?.to_vec()).ok()?;
        let len = u32::from_be_bytes(take(4)?.try_into().ok()?) as usize;
        out.push(Page { path, data: take(len)?.to_vec() });
    }
    Some(out)
}

/// The pages in this app. Damaged: none, and the log says so (the selftest and every copy check them too).
pub fn pack() -> &'static Pack {
    static PACK: OnceLock<Pack> = OnceLock::new();
    PACK.get_or_init(|| {
        let pages = payload::get("NOTES.BIN").map_err(|e| e.to_string()).and_then(|d| read_pack(&d).ok_or("NOTES.BIN can't be read".into())).unwrap_or_else(|e| {
            log::line(&format!("notes: {e}"));
            vec![]
        });
        Pack { units: units(&pages), pages }
    })
}

/// The tick a file belongs to. One right in NOTES goes with each of its folders: "NOTES".
fn group(path: &str) -> &str {
    let mut at = path.match_indices('/').map(|m| m.0);
    let top = at.next().map_or("", |i| &path[..i]);
    if top == SPLIT { at.next().map_or(top, |i| &path[..i]) } else { top }
}

fn units(pages: &[Page]) -> Vec<Unit> {
    let mut out: Vec<Unit> = vec![];
    for p in pages {
        let id = group(&p.path);
        if id == SPLIT {
            continue;
        }
        if out.last().is_none_or(|u| u.id != id) {
            // The Notes app's folders say so: there is a "Biology" of tables beside its notes on Biology.
            let title = pages.iter().find(|t| t.path.strip_prefix(id) == Some("/TITLE.TXT")).map(|t| String::from_utf8_lossy(&t.data).trim().to_string());
            let mine: Vec<&Page> = pages.iter().filter(|p| group(&p.path) == id).collect();
            let put: Vec<(&Page, Option<u64>)> = mine.iter().map(|p| (*p, None)).collect();
            out.push(Unit { id: id.into(), title: format!("{}{}", if id.starts_with(SPLIT) { "Notes: " } else { "" }, title.unwrap_or_else(|| id.into())), pages: mine.iter().filter(|p| !p.path.ends_with(TITLE)).count(), room: room(&put, &Sizes::new()) });
        }
    }
    out
}

pub fn none() -> Vec<bool> {
    vec![false; pack().units.len()]
}

/// The ticked subjects' folders, and NOTES' own files with any of its folders.
fn groups(on: &[bool]) -> BTreeSet<&'static str> {
    let mut out: BTreeSet<&str> = pack().units.iter().zip(on).filter(|(_, on)| **on).map(|(u, _)| u.id.as_str()).collect();
    if out.iter().any(|id| id.split('/').next() == Some(SPLIT)) {
        out.insert(SPLIT);
    }
    out
}

fn chosen(on: &[bool]) -> impl Iterator<Item = &'static Page> {
    let g = groups(on);
    pack().pages.iter().filter(move |p| g.contains(group(&p.path)))
}

/// Everything in EACT, by its path in capitals. What can't be read counts as not there: the copy looks again.
pub fn on_drive(root: &Path) -> Sizes {
    fn walk(dir: &Path, at: &str, out: &mut Sizes) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let (Ok(m), name) = (e.metadata(), format!("{at}{}", e.file_name().to_string_lossy().to_ascii_uppercase())) else { continue };
            if m.is_dir() {
                walk(&e.path(), &format!("{name}/"), out);
                out.insert(name + "/", 0);
            } else {
                out.insert(name, m.len());
            }
        }
    }
    let mut out = Sizes::new();
    walk(&root.join(DIR), "", &mut out);
    out
}

/// Every file of this subject is there with our size.
pub fn installed(sizes: &Sizes, unit: usize) -> bool {
    let id = pack().units[unit].id.as_str();
    pack().pages.iter().filter(|p| group(&p.path) == id).all(|p| sizes.get(&p.path) == Some(&(p.data.len() as u64)))
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |p| p.0)
}

/// Room for these pages, each with the size of the file it replaces: whole clusters, new folders, and the pages of a folder
/// that are there twice until it is done.
fn room(put: &[(&Page, Option<u64>)], sizes: &Sizes) -> u64 {
    let mut new: BTreeMap<&str, u64> = BTreeMap::new();
    let mut twice: BTreeMap<&str, u64> = BTreeMap::new();
    let mut need = 0;
    for (p, old) in put {
        need += storage::extra("", p.data.len() as u64, *old);
        let mut d = folder(&p.path);
        if let Some(o) = old {
            *twice.entry(d).or_default() += storage::extra("", *o, None);
        }
        *new.entry(d).or_default() += 1;
        while let Some((up, _)) = d.rsplit_once('/') {
            *new.entry(up).or_default() += 1;
            d = up;
        }
    }
    // An entry is 32 bytes; a page has a second one while it is put in place.
    need += new.iter().filter(|(d, _)| !sizes.contains_key(&format!("{d}/"))).map(|(_, n)| storage::extra("", (2 * n + 2) * 32, None)).sum::<u64>();
    need + twice.values().max().copied().unwrap_or(0)
}

/// The record's own growth, with this many pages in it.
fn record_room(pages: usize, now: Option<u64>) -> u64 {
    storage::extra("", 512 + 10 * pages as u64, now)
}

/// Room the copy takes, from sizes alone. The copy itself counts again with the real bytes.
pub fn need(sizes: &Sizes, on: &[bool]) -> u64 {
    let put: Vec<_> = chosen(on).map(|p| (p, sizes.get(&p.path).copied())).filter(|(p, s)| *s != Some(p.data.len() as u64)).collect();
    // EACT itself, when it isn't there.
    let top = if sizes.is_empty() { storage::extra("", 1, None) } else { 0 };
    if put.is_empty() { 0 } else { room(&put, sizes) + top + record_room(pack().pages.len(), None) }
}

/// What the record says of a page: the start of the SHA-256 of its path and bytes.
pub fn mark(path: &str, data: &[u8]) -> String {
    payload::sha256_hex(&[path.as_bytes(), b"\0", data].concat())[..8].to_string()
}

/// The marks under each subject's folder. A record cut short knows fewer pages: those count as the person's and stay.
type Marks = BTreeMap<String, BTreeSet<String>>;

fn read_record(root: &Path) -> Marks {
    let mut out = Marks::new();
    let Ok(t) = files::read_drive(&root.join(RECORD)) else { return out };
    let t = String::from_utf8_lossy(&t).into_owned();
    let mut at = String::new();
    for l in t.lines().skip_while(|l| *l != HEAD).skip(1) {
        if let Some(g) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            at = g.into();
        } else if l.len() == 8 && !at.is_empty() {
            out.entry(at.clone()).or_default().insert(l.into());
        }
    }
    out
}

fn write_record(root: &Path, m: &Marks) -> io::Result<()> {
    let mut s = format!("{HEAD}\r\n");
    for (g, marks) in m.iter().filter(|(_, m)| !m.is_empty()) {
        s += &format!("[{g}]\r\n");
        marks.iter().for_each(|h| s += &format!("{h}\r\n"));
    }
    let to = root.join(RECORD);
    if files::read_drive(&to).is_ok_and(|d| d == s.as_bytes()) {
        return Ok(());
    }
    let tmp = root.join("CGNOTES.TMP");
    files::write_drive(&tmp, s.as_bytes())?;
    fs::rename(tmp, to)
}

/// What a copy of the ticked subjects does to this drive. Reads every page of theirs that is there.
#[derive(Default)]
pub struct Plan {
    /// The pages to write.
    pub put: Vec<&'static Page>,
    /// Changed on the calculator, or not from this app: they stay.
    pub kept: Vec<String>,
    /// As this app put them there, and not among the pages any more.
    pub gone: Vec<String>,
    /// Room it takes with "gone" still there, and what those give back.
    pub need: u64,
    pub back: u64,
    /// Left by a copy that was cut off.
    left: Vec<String>,
    /// The record while it writes, and after.
    during: Marks,
    after: Marks,
}

pub fn plan(root: &Path, on: &[bool]) -> io::Result<Plan> {
    let mut out = Plan::default();
    let groups = groups(on);
    if groups.is_empty() {
        return Ok(out);
    }
    let dir = root.join(DIR);
    let sizes = on_drive(root);
    let was = read_record(root);
    let ours = |path: &str, d: &[u8]| was.get(group(path)).is_some_and(|m| m.contains(&mark(path, d)));
    let mut put = vec![];
    for g in &groups {
        out.after.insert(g.to_string(), BTreeSet::new());
    }
    for p in chosen(on) {
        let old = match sizes.get(&p.path) {
            None => None,
            Some(n) => Some((*n, files::read_drive(&dir.join(&p.path))?)),
        };
        let same = old.as_ref().is_some_and(|(_, d)| *d == p.data);
        if !same && old.as_ref().is_some_and(|(_, d)| !ours(&p.path, d)) {
            out.kept.push(p.path.clone());
            continue;
        }
        out.after.get_mut(group(&p.path)).unwrap().insert(mark(&p.path, &p.data));
        if !same {
            put.push((p, old.map(|o| o.0)));
        }
    }
    for path in sizes.keys().filter(|k| !k.ends_with('/') && groups.contains(group(k))) {
        if let Some(stem) = path.strip_suffix(".TMP") {
            if pack().pages.iter().any(|p| p.path.rsplit_once('.').is_some_and(|q| q.0 == stem)) {
                out.left.push(path.clone());
            }
        } else if !pack().pages.iter().any(|p| p.path == *path) && was.contains_key(group(path)) && ours(path, &files::read_drive(&dir.join(path))?) {
            out.gone.push(path.clone());
        }
    }
    for (g, m) in &was {
        out.during.entry(g.clone()).or_default().extend(m.iter().cloned());
        if !groups.contains(g.as_str()) {
            out.after.insert(g.clone(), m.clone());
        }
    }
    for (g, m) in &out.after {
        out.during.entry(g.clone()).or_default().extend(m.iter().cloned());
    }
    let taken = |l: &[String]| l.iter().map(|f| storage::extra("", sizes[f], None)).sum::<u64>();
    if !put.is_empty() {
        let now = fs::metadata(root.join(RECORD)).ok().map(|m| m.len());
        let marks = out.during.values().map(|m| m.len()).sum::<usize>();
        let top = if dir.is_dir() { 0 } else { storage::extra("", 1, None) };
        // (the record too is there twice for a moment)
        out.need = (room(&put, &sizes) + top + record_room(marks, now) + now.map_or(0, |n| storage::extra("", n, None))).saturating_sub(taken(&out.left));
    }
    out.back = taken(&out.gone);
    out.put = put.into_iter().map(|p| p.0).collect();
    Ok(out)
}

/// Bytes the bar counts for each page beside its own: a small file is mostly the work around it.
pub const EACH: usize = 25_000;

/// How far the bar goes for this plan.
pub fn steps(plan: &Plan) -> usize {
    plan.put.iter().map(|p| EACH + p.data.len()).sum()
}

pub fn install(root: &Path, free: u64, plan: &Plan, progress: &mut dyn FnMut(usize)) -> Result<(), String> {
    install_until(root, free, plan, progress, &mut || Ok(()))
}

/// "step" runs before every change to the drive (the selftest stops there, as a pulled cable does).
/// A page is written beside its place and moved there once its whole folder is on the drive, so one that is cut off is never
/// taken for a changed one. The record knows every page before the first is written. At the end each one is read back.
pub fn install_until(root: &Path, free: u64, plan: &Plan, progress: &mut dyn FnMut(usize), step: &mut dyn FnMut() -> io::Result<()>) -> Result<(), String> {
    if plan.need > free + plan.back {
        return Err(format!("needs {} bytes, {free} free", plan.need));
    }
    // Nothing ticked.
    if plan.after.is_empty() {
        return Ok(());
    }
    let dir = root.join(DIR);
    let remove = |list: &[String], step: &mut dyn FnMut() -> io::Result<()>| -> io::Result<()> {
        for f in list {
            step()?;
            fs::remove_file(dir.join(f))?;
            // A folder with nothing left in it goes too; any other can't be removed this way.
            let _ = fs::remove_dir(dir.join(folder(f)));
        }
        Ok(())
    };
    let r = (|| -> io::Result<()> {
        remove(&plan.left, step)?;
        let first = plan.need > free;
        if first {
            remove(&plan.gone, step)?;
        }
        if !plan.put.is_empty() {
            step()?;
            write_record(root, &plan.during)?;
        }
        let mut done = 0;
        for pages in plan.put.chunk_by(|a, b| folder(&a.path) == folder(&b.path)) {
            fs::create_dir_all(dir.join(folder(&pages[0].path)))?;
            let tmp = |p: &Page| dir.join(&p.path).with_extension("TMP");
            for p in pages {
                step()?;
                let mut f = files::create_drive(&tmp(p))?;
                files::write_calc(&mut f, &p.data)?;
                // (elsewhere the whole folder at once, below: one page at a time takes far longer)
                #[cfg(windows)]
                f.sync_all()?;
                done += EACH + p.data.len();
                progress(done);
            }
            storage::sync_dir(root);
            for p in pages {
                step()?;
                fs::rename(tmp(p), dir.join(&p.path))?;
            }
        }
        storage::sync_dir(root);
        for p in &plan.put {
            if files::read_drive(&dir.join(&p.path))? != p.data {
                return Err(io::Error::other(format!("{DIR}/{} did not read back the same", p.path)));
            }
        }
        if !first {
            remove(&plan.gone, step)?;
        }
        // Pages that were all there already, on a full calculator: then without the record, and they count as the person's.
        let marks = plan.after.values().map(|m| m.len()).sum();
        if !plan.put.is_empty() || record_room(marks, None) <= free {
            write_record(root, &plan.after)?;
        }
        storage::sync_dir(root);
        Ok(())
    })();
    r.map_err(|e| e.to_string())
}
