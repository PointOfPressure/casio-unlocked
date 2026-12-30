//! CG100+ as its own thing: a list says what a version is made of (parts, files, SHA-256, the loader it needs), and the
//! files come from wherever they are: inside this app, the cache folder, or the net. This module knows no part by
//! name. DESIGN-v200inst.md says why it is built this way. No window code here: the selftest runs all of it.

use crate::apps::{Fail, Look};
use crate::device::Usb;
use crate::layout::Layout;
use crate::payload::{self, Menu};
use crate::update::{self, Json, newer, parse_json, parse_version};
use crate::{files, log, storage};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The newest CG100+ release holds the list beside CG100+'s source; the files themselves are on Pages (tools/release.sh).
pub const LIST_URL: &str = "https://github.com/PointOfPressure/cg100-plus/releases/latest/download/cgplus.json";
/// The list of the CG100+ inside this app (tools/cgplus-list.py).
const BUILT_IN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/payload/cgplus.json"));
/// The core: the file the add-in menu starts.
pub const CORE: &str = "CGOS.g3a";
/// What is on the calculator, in its root.
pub const RECORD: &str = "CGPLUS.INF";
/// The answers to "What do you study?", for CG100+ to read once at its next start and delete (PARTS-FORMAT.md).
pub const ANSWERS: &str = "CGSUBJ.TXT";
const ANSWERS_MAX: usize = 400;
const LOADER: &str = "mpm.bin";
/// Nothing in CG100+ comes near this; a bigger number is a mistake in the list.
const MAX_FILE: u64 = 14 << 20;

// ------------------------------------------------------------------ the list

#[derive(Debug, Clone, PartialEq)]
pub struct PFile {
    /// Its name on the drive ("CGOS.g3a", "CGPLUS/PYTHON.BIN").
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// The set id that core and parts share ("CGSET:" in the core, 0x10 in a part). "" for 1.0.x.
    pub build: String,
    /// "" for a file that is only inside the app.
    pub url: String,
    /// Only for this storage (the core has one build for 4.7 MB and one for 15 MB in 1.0.x). None: both.
    pub storage: Option<Layout>,
}

#[derive(Debug, Clone, PartialEq)]
/// What a part is for, when it is a subject's (Python isn't one).
pub struct Subject {
    /// Its name in CGSUBJ.TXT.
    pub id: String,
    pub level: String,
    /// Exam boards to choose from, as CGSUBJ.TXT names them. The first one is the usual one.
    pub boards: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub id: String,
    pub title: String,
    pub about: String,
    /// Always on, no tick.
    pub needed: bool,
    /// Not even the page with every file has a tick for it: CG100+ is no use without it.
    pub must: bool,
    /// Ticked for someone who hasn't chosen.
    pub on: bool,
    /// Ids of parts that must be there too.
    pub needs: Vec<String>,
    pub subject: Option<Subject>,
    pub files: Vec<PFile>,
}

/// One tick on the "What do you study?" page: a subject with all its parts, or a part that is no subject's.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The subject's name, or the part's id.
    pub id: String,
    pub subject: bool,
    pub title: String,
    pub about: String,
    pub level: String,
    pub boards: Vec<String>,
    pub parts: Vec<usize>,
    /// Its files are always sent: the tick only says whether the person takes the subject.
    pub always: bool,
}

/// The answers, one for each of List::rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Ticks {
    pub on: Vec<bool>,
    /// Which of the row's boards. None: this app can't know (CG100+ was put on by hand), so nobody is told a guess.
    pub board: Vec<Option<usize>>,
    /// One for each of List::parts, when the person chose file by file. None: the files follow from the ticks.
    pub files: Option<Vec<bool>>,
}

/// When this CG100+ can't run under the OS that is on the calculator.
#[derive(Debug, Clone, PartialEq)]
pub struct OsNeed {
    pub why: String,
    /// It needs the 15 MB storage.
    pub small: bool,
    /// Loaders (SHA-256) that came with an OS that is too old.
    pub loaders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct List {
    pub version: String,
    pub date: String,
    pub news: Vec<String>,
    pub parts: Vec<Part>,
    /// The add-in menu this CG100+ needs, as a file "mpm.bin".
    pub loader: PFile,
    /// Loaders of ours that it replaces (besides the ones this app knows).
    pub replaces: Vec<String>,
    pub os: Option<OsNeed>,
    /// Cores of other versions: (SHA-256, version).
    pub known: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Bad {
    /// Written for a later app.
    NeedsNewerApp,
    Damaged(&'static str),
}

/// A part file's name: CG*.CGP, or .CG*.CGP (the dot hides it on the calculator, since 29 Dec 2026; the lists from
/// before have none). Gives it without the dot.
fn part_name(name: &str) -> Option<&str> {
    let n = name.strip_prefix('.').unwrap_or(name);
    let up = n.to_ascii_uppercase();
    (up.starts_with("CG") && up.ends_with(".CGP") && !n.contains('/')).then_some(n)
}

/// The same part file under its other name: with the dot for one without, and back.
pub fn other_name(name: &str) -> Option<String> {
    part_name(name).map(|n| if n.len() < name.len() { n.to_string() } else { format!(".{n}") })
}

/// A name this app may write on the drive: 8.3, one folder deep at most, and never the person's own files.
/// A dot in front only for a part file.
pub fn legal(name: &str) -> bool {
    let name = part_name(name).unwrap_or(name);
    let part = |p: &str| {
        let (stem, ext) = p.split_once('.').unwrap_or((p, ""));
        let ok = |s: &str, n: usize| s.len() <= n && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-$~".contains(&b));
        !stem.is_empty() && ok(stem, 8) && ok(ext, 3)
    };
    let mut it = name.split('/');
    let (Some(a), b, None) = (it.next(), it.next(), it.next()) else { return false };
    let up = name.to_ascii_uppercase();
    // Settings, variables and the like are CG100P.*; the record and the loader have their own handling.
    let theirs = up.starts_with("CG100P") || up.starts_with("CUDB") || up == RECORD || up == ANSWERS || up.starts_with("MPM.") || up.starts_with("PUTLAST");
    // What a copy uses on its way (tmp_name).
    let ours = up.starts_with("CGNEW");
    part(a) && b.is_none_or(part) && !theirs && !ours
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_list(text: &str) -> Result<List, Bad> {
    use Bad::Damaged as D;
    let j = parse_json(text).ok_or(D("not JSON"))?;
    match j.get("format").and_then(Json::num) {
        Some(f) if f == 1.0 => {}
        Some(f) if f > 1.0 => return Err(Bad::NeedsNewerApp),
        _ => return Err(D("no format")),
    }
    let text = |j: &Json, k: &str| j.get(k).and_then(Json::str).map(|s| s.trim().to_string());
    let arr = |j: &Json, k: &str| if let Some(Json::Arr(v)) = j.get(k) { v.clone() } else { vec![] };
    let yes = |j: &Json, k: &str| j.get(k) == Some(&Json::Bool(true));
    let hashes = |j: &Json, k: &str| -> Result<Vec<String>, Bad> {
        arr(j, k).iter().map(|h| h.str().map(str::to_ascii_lowercase).filter(|h| hex64(h)).ok_or(D("a SHA-256"))).collect()
    };
    let one = |j: &Json, name: String| -> Result<PFile, Bad> {
        let size = j.get("size").and_then(Json::num).filter(|n| *n >= 1.0 && *n <= MAX_FILE as f64 && n.fract() == 0.0).ok_or(D("a size"))?;
        let sha256 = text(j, "sha256").map(|s| s.to_ascii_lowercase()).filter(|s| hex64(s)).ok_or(D("a SHA-256"))?;
        let url = text(j, "url").unwrap_or_default();
        if !url.is_empty() && !update::good_url(&url) {
            return Err(D("an address"));
        }
        let storage = match text(j, "storage").as_deref() {
            None => None,
            Some("small") => Some(Layout::Stock),
            Some("big") => Some(Layout::Big),
            _ => return Err(D("a storage")),
        };
        Ok(PFile { name, size: size as u64, sha256, build: text(j, "build").unwrap_or_default(), url, storage })
    };
    let version = text(&j, "version").filter(|v| parse_version(v).is_some()).ok_or(D("a version"))?;
    let mut parts = vec![];
    for p in arr(&j, "parts") {
        let id = text(&p, "id").filter(|i| !i.is_empty() && i.len() <= 16 && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).ok_or(D("a part's id"))?;
        let title = text(&p, "title").filter(|t| !t.is_empty()).ok_or(D("a part's title"))?;
        let mut fs = vec![];
        for f in arr(&p, "files") {
            let name = text(&f, "name").filter(|n| legal(n)).ok_or(D("a file name"))?;
            fs.push(one(&f, name)?);
        }
        let word = |s: &str| (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        let subject = match text(&p, "subject") {
            None => None,
            Some(id) => {
                let boards: Vec<String> = arr(&p, "boards").iter().filter_map(|b| b.str().map(str::to_string)).collect();
                if !word(&id) || !boards.iter().all(|b| word(b)) {
                    return Err(D("a subject"));
                }
                Some(Subject { id, level: text(&p, "level").unwrap_or_default(), boards })
            }
        };
        if fs.is_empty() || parts.iter().any(|q: &Part| q.id == id) {
            return Err(D("a part"));
        }
        parts.push(Part { id, title, about: text(&p, "about").unwrap_or_default(), needed: yes(&p, "needed"), must: p.get("must").map_or(yes(&p, "needed"), |_| yes(&p, "must")), on: yes(&p, "on"), needs: arr(&p, "needs").iter().filter_map(|n| n.str().map(str::to_string)).collect(), subject, files: fs });
    }
    if parts.iter().any(|p| p.needs.iter().any(|n| !parts.iter().any(|q| q.id == *n))) {
        return Err(D("a part that needs one that isn't there"));
    }
    // The same drive name twice for one storage would have two contents.
    let all: Vec<&PFile> = parts.iter().flat_map(|p| &p.files).collect();
    for (i, a) in all.iter().enumerate() {
        if all[..i].iter().any(|b| a.name.eq_ignore_ascii_case(&b.name) && (a.storage.is_none() || b.storage.is_none() || a.storage == b.storage)) {
            return Err(D("a file twice"));
        }
    }
    let os = match j.get("os") {
        None | Some(Json::Null) => None,
        Some(o) => Some(OsNeed { why: text(o, "why").filter(|w| !w.is_empty()).ok_or(D("the reason for an OS write"))?, small: yes(o, "small"), loaders: hashes(o, "loaders")? }),
    };
    let core = |l: Layout| parts.iter().any(|p| p.needed && p.files.iter().any(|f| f.name == CORE && f.storage.is_none_or(|s| s == l)));
    if !core(Layout::Big) || !(core(Layout::Stock) || os.as_ref().is_some_and(|o| o.small)) {
        return Err(D("no core"));
    }
    let l = j.get("loader").ok_or(D("no loader"))?;
    let known = arr(&j, "known")
        .iter()
        .map(|k| Some((text(k, "sha256").map(|s| s.to_ascii_lowercase()).filter(|s| hex64(s))?, text(k, "version").filter(|v| parse_version(v).is_some())?)))
        .collect::<Option<Vec<_>>>()
        .ok_or(D("a known version"))?;
    let list = List {
        version,
        date: text(&j, "date").unwrap_or_default(),
        news: arr(&j, "news").iter().filter_map(|n| n.str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).take(4).collect(),
        loader: one(l, LOADER.into())?,
        replaces: hashes(l, "replaces")?,
        parts,
        os,
        known,
    };
    // Every subject with its longest board has to fit in the answers' file.
    let rows = list.rows();
    let longest = |r: &Row| (0..r.boards.len()).max_by_key(|b| r.boards[*b].len());
    if list.answers(&Ticks { on: vec![true; rows.len()], board: rows.iter().map(longest).collect(), files: None }).is_some_and(|a| a.len() > ANSWERS_MAX) {
        return Err(D("too many subjects"));
    }
    Ok(list)
}

impl List {
    /// The page's ticks: the subjects in the list's order, then the parts that are no subject's and may be left out.
    pub fn rows(&self) -> Vec<Row> {
        let mut out: Vec<Row> = vec![];
        for (i, p) in self.parts.iter().enumerate() {
            let Some(s) = &p.subject else { continue };
            if let Some(r) = out.iter_mut().find(|r| r.id == s.id) {
                r.parts.push(i);
                r.always &= p.needed;
            } else {
                out.push(Row { id: s.id.clone(), subject: true, title: p.title.clone(), about: p.about.clone(), level: s.level.clone(), boards: s.boards.clone(), parts: vec![i], always: p.needed });
            }
        }
        for (i, p) in self.parts.iter().enumerate().filter(|(_, p)| p.subject.is_none() && !p.needed) {
            out.push(Row { id: p.id.clone(), subject: false, title: p.title.clone(), about: p.about.clone(), level: String::new(), boards: vec![], parts: vec![i], always: false });
        }
        out
    }
    /// The parts these ticks put on the calculator, with what they need.
    pub fn wanted(&self, t: &Ticks, big: bool) -> Vec<bool> {
        let mut out: Vec<bool> = match &t.files {
            Some(f) => self.locked().iter().zip(f).map(|(l, f)| *l || *f).collect(),
            None => self.parts.iter().map(|p| p.needed).collect(),
        };
        for (r, _) in self.rows().iter().zip(&t.on).filter(|(_, on)| **on && t.files.is_none()) {
            r.parts.iter().for_each(|i| out[*i] = true);
        }
        self.with_needs(&mut out);
        (0..out.len()).map(|i| out[i] && self.offered(i, big)).collect()
    }
    fn with_needs(&self, on: &mut [bool]) {
        while let Some(k) = (0..on.len()).find(|k| !on[*k] && self.parts.iter().zip(on.iter()).any(|(p, on)| *on && p.needs.contains(&self.parts[*k].id))) {
            on[k] = true;
        }
    }
    /// Parts no page can leave out: "must", and what those need.
    pub fn locked(&self) -> Vec<bool> {
        let mut out: Vec<bool> = self.parts.iter().map(|p| p.must).collect();
        self.with_needs(&mut out);
        out
    }
    /// A tick on the subjects' page.
    pub fn set_row(&self, t: &mut Ticks, i: usize, on: bool, big: bool) {
        t.on[i] = on;
        let Some(f) = &mut t.files else { return };
        let r = &self.rows()[i];
        if on {
            r.parts.iter().for_each(|k| f[*k] = true);
            self.with_needs(f);
        } else {
            // A file that another one needs stays, as does one that is always sent.
            for k in r.parts.iter().copied().filter(|k| !self.parts[*k].needed) {
                f[k] = (0..f.len()).any(|j| f[j] && !r.parts.contains(&j) && self.parts[j].needs.contains(&self.parts[k].id));
            }
        }
        self.settle(t, big);
    }
    /// A tick on the page with every file: it brings the files it needs. Without it goes what needs it.
    pub fn set_file(&self, t: &mut Ticks, k: usize, on: bool, big: bool) {
        let (mut f, locked) = (self.wanted(t, big), self.locked());
        f[k] = on || locked[k];
        if on {
            self.with_needs(&mut f);
        } else {
            while let Some(j) = (0..f.len()).find(|j| f[*j] && !locked[*j] && self.parts[*j].needs.iter().any(|n| (0..f.len()).any(|k| !f[k] && self.parts[k].id == *n))) {
                f[j] = false;
            }
        }
        // A subject is taken with its first file, and left with its last.
        for (i, r) in self.rows().iter().enumerate() {
            t.on[i] = if on && r.parts.contains(&k) { true } else { t.on[i] && r.parts.iter().any(|p| f[*p]) };
        }
        t.files = Some(f);
        self.settle(t, big);
    }
    pub fn set_all(&self, t: &mut Ticks, on: bool, big: bool) {
        let locked = self.locked();
        for (i, r) in self.rows().iter().enumerate() {
            t.on[i] = self.row_offered(r, big) && r.parts.iter().any(|k| on || locked[*k]);
        }
        t.files = Some(locked.iter().map(|l| on || *l).collect());
        self.settle(t, big);
    }
    /// The files the ticks bring anyway are no choice of their own.
    fn settle(&self, t: &mut Ticks, big: bool) {
        if self.wanted(t, big) == self.wanted(&Ticks { files: None, ..t.clone() }, big) {
            t.files = None;
        }
    }
    /// What a tick brings along, beside what is always sent.
    pub fn row_bytes(&self, r: &Row, big: bool) -> u64 {
        let mut on: Vec<bool> = (0..self.parts.len()).map(|i| r.parts.contains(&i)).collect();
        self.with_needs(&mut on);
        (0..on.len()).filter(|i| on[*i] && !self.parts[*i].needed).map(|i| self.part_bytes(i, big)).sum()
    }
    pub fn row_offered(&self, r: &Row, big: bool) -> bool {
        r.parts.iter().any(|i| self.offered(*i, big))
    }
    /// Room these ticks take on the drive, in whole clusters.
    pub fn takes(&self, t: &Ticks, big: bool) -> u64 {
        let w = self.wanted(t, big);
        (0..w.len()).filter(|i| w[*i]).map(|i| clusters(self, i, big) as u64).sum()
    }
    /// CGSUBJ.TXT for these ticks. None: this list has no subjects, or none is ticked.
    pub fn answers(&self, t: &Ticks) -> Option<String> {
        let mut s = String::from("CG100+ subjects 1\r\n");
        let head = s.len();
        for (i, r) in self.rows().iter().enumerate().filter(|(i, r)| r.subject && t.on[*i]) {
            s += &r.id;
            // One board is no choice.
            if let Some(b) = t.board[i].and_then(|b| r.boards.get(b)).filter(|_| r.boards.len() > 1) {
                s += &format!("={b}");
            }
            s += "\r\n";
        }
        (s.len() > head).then_some(s)
    }
    /// The same subjects with the same boards?
    pub fn same_subjects(&self, a: &Ticks, b: &Ticks) -> bool {
        self.rows().iter().enumerate().filter(|(_, r)| r.subject).all(|(i, _)| a.on[i] == b.on[i] && (!a.on[i] || a.board[i] == b.board[i]))
    }
    /// These ticks (made for "from") on this list: by name, since another version can have other subjects.
    pub fn carry(&self, from: &List, t: &Ticks, base: Ticks) -> Ticks {
        let mut out = base;
        let old = from.rows();
        for (i, r) in self.rows().iter().enumerate() {
            if let Some(k) = old.iter().position(|o| o.id == r.id && o.subject == r.subject) {
                out.on[i] = t.on[k];
                if let Some(b) = t.board[k].and_then(|b| old[k].boards.get(b)) {
                    out.board[i] = r.boards.iter().position(|x| x == b).or(out.board[i]);
                }
            }
        }
        // (both storages have a file of every part but those for 15 MB, and "wanted" leaves these out)
        out.files = t.files.as_ref().map(|f| {
            let usual = self.wanted(&Ticks { files: None, ..out.clone() }, true);
            self.parts.iter().zip(usual).map(|(p, u)| from.parts.iter().position(|o| o.id == p.id).map_or(u, |k| f[k])).collect()
        });
        out
    }
    /// A part's files for this storage.
    pub fn files_of(&self, i: usize, big: bool) -> Vec<&PFile> {
        let l = if big { Layout::Big } else { Layout::Stock };
        self.parts[i].files.iter().filter(|f| f.storage.is_none_or(|s| s == l)).collect()
    }
    /// Parts that exist on this storage (a part can be for 15 MB only).
    pub fn offered(&self, i: usize, big: bool) -> bool {
        !self.files_of(i, big).is_empty()
    }
    pub fn part_bytes(&self, i: usize, big: bool) -> u64 {
        self.files_of(i, big).iter().map(|f| f.size).sum()
    }
    /// Is there anything to choose?
    pub fn choices(&self, big: bool) -> bool {
        self.rows().iter().any(|r| self.row_offered(r, big))
    }
    /// The version a core belongs to.
    /// This loader came with an OS that is too old for this version: what the list says about it.
    pub fn old_os(&self, loader: Option<&String>) -> Option<&OsNeed> {
        self.os.as_ref().filter(|o| loader.is_some_and(|h| o.loaders.contains(h)))
    }
    pub fn version_of(&self, sha: &str) -> Option<&str> {
        if self.parts.iter().flat_map(|p| &p.files).any(|f| f.name == CORE && f.sha256 == sha) {
            return Some(&self.version);
        }
        self.known.iter().find(|(h, _)| h == sha).map(|(_, v)| v.as_str())
    }
}

/// "24 Dec 2026" from "2026-12-24"; anything else as it is.
pub fn nice_date(d: &str) -> String {
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let p: Vec<&str> = d.split('-').collect();
    match (p.first(), p.get(1).and_then(|m| m.parse::<usize>().ok()), p.get(2).and_then(|x| x.parse::<u32>().ok())) {
        (Some(y), Some(m @ 1..=12), Some(day)) if p.len() == 3 => format!("{day} {} {y}", MON[m - 1]),
        _ => d.to_string(),
    }
}

/// The list of the CG100+ inside this app.
pub fn built_in() -> List {
    parse_list(BUILT_IN).expect("payload/cgplus.json (tools/cgplus-list.py) reads")
}

// ------------------------------------------------------------------ the list from the net, and the cache

/// How the list on screen came here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Net {
    /// Asking now.
    Asking,
    /// The net answered this session.
    Fresh,
    /// It didn't: the kept list or the app's own.
    Offline,
    /// The list is written for a later version of this app.
    NewerApp,
}

pub fn cache_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) { var("LOCALAPPDATA") } else { var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache"))) };
    base.unwrap_or_else(std::env::temp_dir).join(if cfg!(windows) { "Casio Unlocked" } else { "casio-unlocked" })
}

/// The model the last OS step met, kept over a restart of the app: over the storage cable an 875 can't be told from an 876.
pub fn keep_model(dir: &Path, m: &str) {
    let _ = fs::create_dir_all(dir).and_then(|_| fs::write(dir.join("model.txt"), m));
}

pub fn last_is_875(dir: &Path) -> bool {
    fs::read(dir.join("model.txt")).is_ok_and(|m| m.starts_with(b"875"))
}

/// The newest list there is: the net's or the kept one, unless the app itself holds a later CG100+.
pub fn best(app: List, other: Option<List>) -> List {
    match other {
        Some(o) if !newer(&app.version, &o.version) => {
            // Versions only one of them knows are still recognised.
            let mut o = o;
            for k in app.known.iter().cloned().chain(app.parts.iter().flat_map(|p| &p.files).filter(|f| f.name == CORE).map(|f| (f.sha256.clone(), app.version.clone()))) {
                if o.version_of(&k.0).is_none() {
                    o.known.push(k);
                }
            }
            o
        }
        _ => app,
    }
}

/// The list kept from the last time the net answered.
pub fn kept(dir: &Path) -> Option<List> {
    parse_list(&fs::read_to_string(dir.join("cgplus.json")).ok()?).ok()
}

/// Reads the list from the net and keeps it. Off the UI thread.
pub fn ask_net(dir: &Path) -> Result<List, Net> {
    let url = std::env::var("CU_CGPLUS_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| LIST_URL.into());
    if std::env::var_os("CU_NO_UPDATE").is_some() {
        log::line("cg100+: list check off (CU_NO_UPDATE)");
        return Err(Net::Offline);
    }
    let text = update::get_text(&url).map_err(|e| {
        log::line(&format!("cg100+: no list ({e})"));
        Net::Offline
    })?;
    match parse_list(&text) {
        Ok(l) => {
            log::line(&format!("cg100+: the list says {} of {}, {} parts", l.version, l.date, l.parts.len()));
            keep(dir, &text, &l);
            Ok(l)
        }
        Err(Bad::NeedsNewerApp) => {
            log::line("cg100+: the list is for a later app");
            Err(Net::NewerApp)
        }
        Err(Bad::Damaged(w)) => {
            log::line(&format!("cg100+: the list is damaged ({w}), not used"));
            Err(Net::Offline)
        }
    }
}

/// Writes the list to the cache and drops files no list needs any more.
pub fn keep(dir: &Path, text: &str, l: &List) {
    let tmp = dir.join("cgplus.new");
    let r = fs::create_dir_all(dir).and_then(|_| fs::write(&tmp, text)).and_then(|_| fs::rename(&tmp, dir.join("cgplus.json")));
    if let Err(e) = r {
        log::line(&format!("cg100+: list not kept: {e}"));
    }
    let used: Vec<&str> = l.parts.iter().flat_map(|p| &p.files).chain([&l.loader]).map(|f| f.sha256.as_str()).collect();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if hex64(&n) && !used.contains(&n.as_str()) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// The file's bytes, from this app or the cache, SHA-256 checked. None: it has to be fetched.
pub fn bytes(dir: &Path, f: &PFile) -> Option<Vec<u8>> {
    if let Some(d) = payload::by_sha(&f.sha256).and_then(|n| payload::get(n).ok()) {
        return Some(d);
    }
    let p = dir.join(&f.sha256);
    let d = fs::read(&p).ok()?;
    if payload::sha256_hex(&d) == f.sha256 {
        return Some(d);
    }
    log::line(&format!("cg100+: the kept copy of {} is damaged, fetching it again", f.name));
    let _ = fs::remove_file(&p);
    None
}

/// What isn't here yet, from sizes (the bytes are checked when they are read).
pub fn missing<'a>(dir: &Path, want: &[&'a PFile]) -> Vec<&'a PFile> {
    want.iter().copied().filter(|f| payload::by_sha(&f.sha256).is_none() && fs::metadata(dir.join(&f.sha256)).map_or(true, |m| m.len() != f.size)).collect()
}

/// Fetches what isn't here. All or nothing for the caller: Err says why, and what came stays in the cache.
pub fn fetch(dir: &Path, want: &[PFile], proto: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
    let need: Vec<&PFile> = want.iter().filter(|f| bytes(dir, f).is_none()).collect();
    let total: u64 = need.iter().map(|f| f.size).sum();
    let mut done = 0;
    fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    for f in need {
        if f.url.is_empty() {
            return Err(format!("{} has no address", f.name));
        }
        let tmp = dir.join(format!("{}.part", &f.sha256[..16]));
        let r = update::download(&f.url, f.size, &f.sha256, &tmp, proto, &mut |n| progress(done + n, total));
        if let Err(e) = r.and_then(|_| fs::rename(&tmp, dir.join(&f.sha256)).map_err(|e| e.to_string())) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("{}: {e}", f.name));
        }
        done += f.size;
        log::line(&format!("cg100+: fetched {} ({} B)", f.name, f.size));
    }
    Ok(())
}

// ------------------------------------------------------------------ what is on the calculator

/// CGPLUS.INF: written by this app only.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Record {
    pub version: String,
    /// Set from before the first change until everything was read back.
    pub writing: bool,
    /// The core it installed.
    pub core: String,
    /// Parts that are no subject's, offered then: (id, ticked).
    pub parts: Vec<(String, bool)>,
    /// Subjects offered then: None = not taken, else the board, "" when this app was never told which.
    pub subjects: Vec<(String, Option<String>)>,
    /// While writing: this copy brings CGSUBJ.TXT, so the one that mends it must too.
    pub tell: bool,
    /// Our files.
    pub files: Vec<String>,
    /// Chosen file by file: (a part's id, taken) of every part offered then. Empty: the files follow from the ticks.
    pub own: Vec<(String, bool)>,
}

impl Record {
    pub fn text(&self) -> String {
        let mut s = format!("CG100+ parts 1\r\nversion {}\r\nstate {}\r\ncore {}\r\n", self.version, if self.writing { "writing" } else { "done" }, self.core);
        for (id, on) in &self.parts {
            s += &format!("{} {id}\r\n", if *on { '+' } else { '-' });
        }
        for (id, b) in &self.subjects {
            s += &match b.as_deref() {
                None => format!("leave {id}\r\n"),
                Some("") => format!("take {id}\r\n"),
                Some(b) => format!("take {id}={b}\r\n"),
            };
        }
        if self.tell && self.writing {
            s += "tell subjects\r\n";
        }
        for (id, on) in &self.own {
            s += &format!("{} {id}\r\n", if *on { "with" } else { "without" });
        }
        for f in &self.files {
            s += &format!("file {f}\r\n");
        }
        s
    }
    /// A record cut short has no "file" lines or no state: it reads as "writing", which asks for a repair.
    pub fn parse(t: &str) -> Record {
        let mut r = Record { writing: true, ..Default::default() };
        for l in t.lines() {
            match l.trim_end().split_once(' ') {
                Some(("version", v)) if parse_version(v).is_some() => r.version = v.into(),
                Some(("state", s)) => r.writing = s != "done",
                Some(("core", h)) if hex64(h) => r.core = h.into(),
                Some((s @ ("+" | "-"), id)) => r.parts.push((id.into(), s == "+")),
                Some(("take", v)) => {
                    let (id, b) = v.split_once('=').unwrap_or((v, ""));
                    r.subjects.push((id.into(), Some(b.into())));
                }
                Some(("leave", id)) => r.subjects.push((id.into(), None)),
                Some(("tell", _)) => r.tell = true,
                Some((s @ ("with" | "without"), id)) => r.own.push((id.into(), s == "with")),
                Some(("file", f)) if legal(f) => r.files.push(f.into()),
                _ => {}
            }
        }
        r
    }
}

impl Record {
    /// It holds choices.
    fn chosen(&self) -> bool {
        !self.parts.is_empty() || !self.subjects.is_empty() || !self.own.is_empty()
    }
}

/// The set id in a core, if it has one: 1.0.x and older are one file with no parts.
pub fn core_set(d: &[u8]) -> Option<String> {
    let at = d.windows(6).position(|w| w == b"CGSET:")? + 6;
    let s = d.get(at..at + 8)?;
    s.iter().all(u8::is_ascii_hexdigit).then(|| String::from_utf8_lossy(s).to_ascii_lowercase())
}

/// (set id, whole) from the first bytes of a part file and its size on the drive. The CRCs are for the calculator.
pub fn part_head(h: &[u8], size: u64) -> Option<(String, bool)> {
    if h.len() < 0x60 || &h[..7] != b"CGPARTS" {
        return Some((String::new(), false));
    }
    let len = u32::from_be_bytes([h[8], h[9], h[10], h[11]]) as u64;
    Some((String::from_utf8_lossy(&h[0x10..0x18]).into_owned(), len == size))
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnCalc {
    /// (SHA-256, whole) of CGOS.g3a: an add-in's header holds its own length.
    pub core: Option<(String, bool)>,
    pub record: Option<Record>,
    /// SHA-256 of mpm.bin.
    pub loader: Option<String>,
    /// The core's set id.
    pub set: Option<String>,
    /// Part files (*.CGP): (name, set id, whole).
    pub parts: Vec<(String, String, bool)>,
    /// Every file on the drive: (name, size).
    pub files: Vec<(String, u64)>,
    /// Our Science add-in, under either name it had (SCIENCE).
    pub science: Vec<String>,
}

/// The Vietnamese school pages were an add-in of their own for a while, under these names. Now they are CG100+'s part VIET.
const SCIENCE: [&str; 2] = ["Science.g3a", ".CGVNSCI.g3a"];
const VIET: &str = "CGVN.CGP";

/// Prob Sim's own part, for some days. Now it is in CASIO, the part with Casio's apps.
const PROB: &str = ".CGPROB.CGP";
const CASIO: &str = "CGCASIO.CGP";

/// Is it ours, and not another add-in called Science? Ours have a build id.
fn our_science(d: &[u8]) -> bool {
    whole_addin(d) && d[0x40..0x48] == *b"Science\0" && d.windows(8).any(|w| w == b"CGBUILD:")
}

pub fn whole_addin(d: &[u8]) -> bool {
    d.len() > 0x7000 && d[..8] == [0xaa, 0xac, 0xbd, 0xaf, 0x90, 0x88, 0x9a, 0x8d] && !u32::from_be_bytes([d[0x10], d[0x11], d[0x12], d[0x13]]) as usize == d.len()
}

pub fn read_calc(root: &Path, core: Option<&[u8]>, loader: Option<&[u8]>) -> OnCalc {
    let files: Vec<_> = files::scan(root).unwrap_or_default().into_iter().filter(|e| !e.dir).collect();
    let head = |name: &str| -> Vec<u8> {
        use std::io::Read;
        let mut h = vec![];
        let _ = fs::File::open(root.join(name)).and_then(|f| f.take(0x60).read_to_end(&mut h));
        h
    };
    let cgp = files.iter().filter(|e| e.name.to_ascii_uppercase().ends_with(".CGP") && !eact_part(&e.name));
    OnCalc {
        set: core.and_then(core_set),
        parts: cgp.filter_map(|e| part_head(&head(&e.name), e.size).map(|(s, w)| (e.name.clone(), s, w))).collect(),
        core: core.map(|d| (payload::sha256_hex(d), whole_addin(d))),
        record: files::read_drive(&root.join(RECORD)).ok().map(|d| Record::parse(&String::from_utf8_lossy(&d))),
        loader: loader.map(payload::sha256_hex),
        science: SCIENCE.iter().filter(|n| files::read_drive(&root.join(n)).is_ok_and(|d| our_science(&d))).map(|n| n.to_string()).collect(),
        files: files.into_iter().map(|e| (e.name, e.size)).collect(),
    }
}

impl OnCalc {
    pub fn size(&self, name: &str) -> Option<u64> {
        self.files.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|f| f.1)
    }
    /// It's there, under this name or its other one.
    fn there(&self, name: &str) -> bool {
        self.size(name).is_some() || other_name(name).is_some_and(|o| self.size(&o).is_some())
    }
    fn has(&self, f: &PFile) -> bool {
        if f.name == LOADER {
            return self.loader.as_ref() == Some(&f.sha256);
        }
        self.size(&f.name) == Some(f.size)
            && (f.name != CORE || self.core.as_ref().is_some_and(|c| c.0 == f.sha256))
            && self.parts.iter().find(|p| p.0.eq_ignore_ascii_case(&f.name)).is_none_or(|p| p.2 && (f.build.is_empty() || p.1 == f.build))
    }
    /// A part cut short, or of another build than the core: CG100+ won't run it.
    /// (A part with a mark of its own instead of a set id fits every core: giac.)
    /// Dotted files that aren't CG100+'s don't count: nothing here would take them away.
    fn odd_part(&self, list: &List) -> bool {
        let ours = ours(list, self);
        let set = |s: &str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
        self.set.as_ref().is_some_and(|s| self.parts.iter().filter(|p| !p.0.starts_with('.') || ours.contains(&p.0)).any(|p| !p.2 || (set(&p.1) && p.1 != *s)))
    }
    /// Nobody has chosen anything for it yet: no CG100+, or one from before there were subjects.
    pub fn fresh(&self) -> bool {
        self.parts.is_empty() && !self.record.as_ref().is_some_and(Record::chosen)
    }
    /// The version of the CG100+ on it, when it's one the list or its own record knows.
    pub fn version(&self, list: &List) -> Option<String> {
        let sha = &self.core.as_ref()?.0;
        list.version_of(sha).map(str::to_string).or_else(|| self.record.as_ref().filter(|r| r.core == *sha && !r.version.is_empty()).map(|r| r.version.clone()))
    }
}

/// The ticks to start with: what they chose before, else what is on the drive. For a calculator nobody has chosen for:
/// the subject whose files are always sent, and the list's defaults of the rest as far as they fit in "room" (what the
/// drive would have free without any CG100+).
pub fn picks(list: &List, on: &OnCalc, big: bool, room: u64) -> Ticks {
    let rows = list.rows();
    let rec = on.record.as_ref().filter(|r| r.chosen());
    let there = |r: &Row| r.parts.iter().any(|i| list.files_of(*i, big).iter().any(|f| on.there(&f.name)));
    let usual = rows.iter().position(|r| r.subject && r.always).or_else(|| rows.iter().position(|r| r.subject));
    let first = |r: &Row| (!r.boards.is_empty()).then_some(0);
    let mut t = Ticks { on: vec![false; rows.len()], board: rows.iter().map(first).collect(), files: None };
    for (i, r) in rows.iter().enumerate().filter(|(_, r)| list.row_offered(r, big)) {
        t.on[i] = match rec {
            Some(k) if r.subject => match k.subjects.iter().find(|s| s.0 == r.id) {
                Some((_, Some(b))) => {
                    if r.boards.len() > 1 {
                        t.board[i] = r.boards.iter().position(|x| x == b).or(if b.is_empty() { None } else { Some(0) });
                    }
                    true
                }
                _ => false,
            },
            Some(k) => k.parts.iter().any(|p| p.0 == r.id && p.1),
            None if on.fresh() => usual == Some(i),
            None => {
                if there(r) && r.boards.len() > 1 {
                    t.board[i] = None;
                }
                there(r)
            }
        };
    }
    // The list's defaults: all of them on a new calculator, else those it has not been offered yet.
    let new = new_rows(list, on, big);
    if on.fresh() || !new.is_empty() {
        let usual: Vec<usize> = (0..rows.len()).filter(|i| !rows[*i].subject && !t.on[*i] && (on.fresh() || new.contains(i)) && list.row_offered(&rows[*i], big) && list.parts[rows[*i].parts[0]].on).collect();
        for i in usual {
            t.on[i] = true;
            t.on[i] = list.takes(&t, big) <= room;
        }
    }
    // Chosen file by file: what a later version brings is as its ticks say.
    if let Some(k) = rec.filter(|r| !r.own.is_empty()) {
        let usual = list.wanted(&t, big);
        t.files = Some(list.parts.iter().zip(usual).map(|(p, u)| k.own.iter().find(|o| o.0 == p.id).map_or(u, |o| o.1)).collect());
        list.settle(&mut t, big);
    }
    t
}

/// Ticks this calculator has never been offered: a later version brought them, or its parts were put on by hand
/// (no record of a choice), and then those it doesn't have.
pub fn new_rows(list: &List, on: &OnCalc, big: bool) -> Vec<usize> {
    if on.fresh() {
        return vec![];
    }
    let there = |r: &Row| r.parts.iter().any(|i| list.files_of(*i, big).iter().any(|f| on.there(&f.name)));
    let rec = on.record.as_ref().filter(|r| r.chosen());
    let known = |r: &Row| match rec {
        None => there(r),
        Some(k) if r.subject => k.subjects.iter().any(|s| s.0 == r.id),
        Some(k) => k.parts.iter().any(|p| p.0 == r.id),
    };
    list.rows().iter().enumerate().filter(|(_, r)| list.row_offered(r, big) && !known(r)).map(|(i, _)| i).collect()
}

/// Is there something to ask before CG100+ goes on? Once for a calculator nobody has chosen for, and once for each new tick.
pub fn asks(list: &List, on: &OnCalc, big: bool) -> bool {
    list.choices(big) && (on.fresh() || !new_rows(list, on, big).is_empty())
}

fn clusters(list: &List, i: usize, big: bool) -> i64 {
    list.files_of(i, big).iter().map(|f| storage::extra(&f.name, f.size, None) as i64).sum()
}

/// What CG100+ (all of the list's and the record's files) takes on the drive now.
pub fn takes_now(list: &List, on: &OnCalc) -> u64 {
    ours(list, on).iter().filter_map(|n| on.size(n)).map(|s| storage::extra("", s, None)).sum()
}

/// Every file name that is CG100+'s, in the list or by the record.
fn ours(list: &List, on: &OnCalc) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    let rec = on.record.iter().flat_map(|r| r.files.iter().cloned());
    // A part file no list names any more (CGSCI.CGP of the test builds) is still CG100+'s.
    // One with a dot only when the list or the record names it.
    let odd = on.parts.iter().map(|p| p.0.clone()).filter(|n| n.to_ascii_uppercase().starts_with("CG") && legal(n));
    // Each under both its names: a list with dots takes the place of one without, and back.
    let named = list.parts.iter().flat_map(|p| p.files.iter().map(|f| f.name.clone())).chain(rec);
    for n in named.flat_map(|n| [other_name(&n), Some(n)]).flatten().chain(odd) {
        if !eact_part(&n) && !v.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
            v.push(n);
        }
    }
    // A list with the Vietnamese pages takes the place of the add-in that had them, one with Casio's apps that of Prob Sim's part.
    let has = |part: &str| list.parts.iter().flat_map(|p| &p.files).any(|f| part_name(&f.name) == Some(part));
    if has(VIET) {
        v.extend(on.science.iter().cloned());
    }
    if has(CASIO) && !v.iter().any(|n| n == PROB) && on.parts.iter().any(|p| p.0 == PROB && !p.1.is_empty()) {
        v.push(PROB.into());
    }
    v
}

/// What one press will do.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Every file CG100+ is to have: the loader if it's ours to replace, the core, the parts.
    pub want: Vec<PFile>,
    /// Ours, on the drive, and not wanted any more.
    pub remove: Vec<String>,
    /// More space than now (negative: it frees some).
    pub more: i64,
    pub record: Record,
    /// CGSUBJ.TXT, when CG100+ is to be told the subjects. It is in "want" too.
    pub answers: Option<String>,
}

impl Plan {
    /// The files that come from this app or the net.
    pub fn files(&self) -> Vec<PFile> {
        self.want.iter().filter(|f| f.name != ANSWERS).cloned().collect()
    }
}

/// eActivity's part file (payload::APPS): its name looks like one of CG100+'s, but CG100+ never mends it or takes it away.
pub fn eact_part(name: &str) -> bool {
    part_name(name).is_some_and(|n| n.eq_ignore_ascii_case("CGEACT.CGP"))
}

/// The loader goes on when there is none, or when the one there is an older one of ours. Any other is left alone.
fn takes_loader(list: &List, on: &OnCalc) -> bool {
    match &on.loader {
        None => true,
        Some(h) => *h != list.loader.sha256 && (list.replaces.contains(h) || payload::old_loaders().contains(&h.as_str())),
    }
}

/// "tell": the person answered on the page, so CG100+ gets their answers. Without it their list on the calculator stays.
pub fn plan(list: &List, t: &Ticks, on: &OnCalc, big: bool, tell: bool) -> Plan {
    let tell = tell || on.record.as_ref().is_some_and(|r| r.writing && r.tell);
    let answers = list.answers(t).filter(|_| tell);
    let mut want = vec![];
    if takes_loader(list, on) {
        want.push(list.loader.clone());
    }
    // Parts first, the core last: until the core changes, the old one starts (PARTS-FORMAT.md).
    let mut core = vec![];
    for i in list.wanted(t, big).iter().enumerate().filter(|w| *w.1).map(|w| w.0) {
        for f in list.files_of(i, big) {
            if f.name == CORE { core.push(f.clone()) } else { want.push(f.clone()) }
        }
    }
    if let Some(a) = &answers {
        want.push(PFile { name: ANSWERS.into(), size: a.len() as u64, sha256: payload::sha256_hex(a.as_bytes()), build: String::new(), url: String::new(), storage: None });
    }
    want.extend(core);
    let (mut parts, mut subjects) = (vec![], vec![]);
    let was = |id: &str| on.record.as_ref().and_then(|r| r.subjects.iter().find(|s| s.0 == id)).map(|s| s.1.clone());
    for (i, r) in list.rows().iter().enumerate().filter(|(_, r)| list.row_offered(r, big)) {
        if !r.subject {
            parts.push((r.id.clone(), t.on[i]));
        } else if answers.is_some() {
            let b = t.board[i].and_then(|b| r.boards.get(b)).cloned().unwrap_or_default();
            subjects.push((r.id.clone(), t.on[i].then_some(b)));
        } else {
            // Not told anything: what was known before, else only that it is there.
            subjects.push((r.id.clone(), was(&r.id).unwrap_or(t.on[i].then(String::new))));
        }
    }
    let wanted = |n: &str| want.iter().any(|f| f.name.eq_ignore_ascii_case(n));
    let remove: Vec<String> = ours(list, on).into_iter().filter(|n| !wanted(n) && on.size(n).is_some()).collect();
    let grow: i64 = want
        .iter()
        .filter(|f| !on.has(f))
        .map(|f| {
            // The old loader is kept as mpm.bin.bak, so it frees nothing.
            let old = on.size(&f.name).filter(|_| f.name != LOADER).map_or(0, |s| storage::extra("", s, None));
            storage::extra("", f.size, None) as i64 - old as i64
        })
        .sum();
    let less: u64 = remove.iter().filter_map(|n| on.size(n)).map(|s| storage::extra("", s, None)).sum();
    let mark = if on.record.is_none() { storage::extra("", 1, None) } else { 0 };
    let files = want.iter().filter(|f| f.name != LOADER && f.name != ANSWERS).map(|f| f.name.clone()).collect();
    let own = if t.files.is_some() { list.wanted(t, big).iter().enumerate().filter(|(i, _)| list.offered(*i, big)).map(|(i, w)| (list.parts[i].id.clone(), *w)).collect() } else { vec![] };
    let core = want.iter().find(|f| f.name == CORE).map(|f| f.sha256.clone()).unwrap_or_default();
    Plan { more: grow - less as i64 + mark as i64, record: Record { version: list.version.clone(), writing: false, core, parts, subjects, tell: answers.is_some(), files, own }, want, remove, answers }
}

// ------------------------------------------------------------------ the first screen

/// What the first screen is about. Each has one headline and at most one red button (src/ui_plus.rs).
#[derive(Debug, Clone, PartialEq)]
pub enum Home {
    /// Nothing plugged in.
    Plug,
    /// A CASIO mode this app doesn't know.
    Strange(String),
    /// OS Update mode: the drive can't be seen, so this is for a first install.
    OsMode,
    /// CG100+ is open with the cable in.
    Open,
    /// USB Flash: the drive is being read.
    Reading,
    /// USB Flash: it can't be read.
    CantRead(String),
    /// Casio's own OS: the whole install.
    First,
    /// The add-in menu is there, CG100+ isn't.
    Add,
    /// The version on it (None: a build no list knows), and a newer one is there to have.
    Update(Option<String>),
    /// This version, complete. Holds the version on the calculator, which can be later than the list's.
    Current(String),
    /// An update was cut off, or CG100+ isn't whole.
    Mend { cut: bool },
    /// The right version, but something of it is missing.
    Partial,
    /// The new version can't run under the OS that is on it: why.
    NeedsOs(String),
    /// Model 875's old add-in menu, where CG100+ crashes.
    OldMenu,
}

pub fn home(usb: &Usb, drive: bool, look: Option<&Look>, err: Option<&str>, list: &List) -> Home {
    match usb {
        Usb::None => return Home::Plug,
        Usb::Update => return Home::OsMode,
        Usb::Link => return Home::Open,
        Usb::Other(p) => return Home::Strange(p.clone()),
        Usb::Storage => {}
    }
    let Some(l) = look.filter(|_| drive) else {
        return err.filter(|_| drive).map_or(Home::Reading, |e| Home::CantRead(e.into()));
    };
    if l.menu == Menu::Old {
        return Home::OldMenu;
    }
    let on = &l.plus;
    // Without the add-in menu, only the 15 MB storage says that our OS is on it: stock has 4.7 MB.
    if on.loader.is_none() && !l.big {
        return Home::First;
    }
    if on.record.as_ref().is_some_and(|r| r.writing) {
        return Home::Mend { cut: true };
    }
    // Before anything that would put this version's files or loader on: an OS older than they need. A CG100+ later than the
    // list's isn't this list's business.
    let has = on.version(list);
    let later = has.as_ref().is_some_and(|v| newer(v, &list.version));
    if let Some(o) = list.old_os(on.loader.as_ref()).filter(|_| !later) {
        return Home::NeedsOs(o.why.clone());
    }
    let Some((_, whole)) = &on.core else { return Home::Add };
    if !whole || on.odd_part(list) {
        return Home::Mend { cut: false };
    }
    if let Some(v) = has.as_ref().filter(|_| later) {
        return Home::Current(v.clone());
    }
    // (another build under this version's number, a test one say, is not this version with a file missing)
    let same = has.is_some() && list.parts.iter().flat_map(|p| &p.files).any(|f| f.name == CORE && on.core.as_ref().is_some_and(|c| c.0 == f.sha256));
    if !same {
        return match list.os.as_ref().filter(|o| o.small && !l.big) {
            Some(o) => Home::NeedsOs(o.why.clone()),
            None => Home::Update(has),
        };
    }
    let p = plan(list, &picks(list, on, l.big, 0), on, l.big, false);
    if p.want.iter().any(|f| !on.has(f)) { Home::Partial } else { Home::Current(list.version.clone()) }
}

/// Would pressing the button change anything on this drive?
pub fn changes(p: &Plan, on: &OnCalc) -> bool {
    !p.remove.is_empty() || p.answers.is_some() || p.want.iter().any(|f| !on.has(f)) || on.record.as_ref().is_some_and(|r| r.writing)
}

// ------------------------------------------------------------------ the copy

fn tmp_name(name: &str, i: usize) -> String {
    let dir = name.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    format!("{dir}CGNEW{i:02}.TMP")
}

fn write_record(root: &Path, r: &Record) -> io::Result<()> {
    files::write_drive(&root.join(RECORD), r.text().as_bytes())
}

/// The bar goes by time, not by bytes: a byte written counts four times a byte read back. On real calculators
/// (install logs, Dec 2026) writing runs at about 250 KB/s and reading at 1 MB/s.
const WRITE: u64 = 4;
/// What the bar gets through in a second, at those speeds.
pub const A_SECOND: u64 = 1_000_000;

/// Puts a plan on the drive. "step" runs before every change to it (the selftest stops there, as a pulled cable does).
/// The record says "writing" until "finish". Everything is refused before the first change if it won't fit.
pub fn put(root: &Path, free: u64, plan: &Plan, data: &[Vec<u8>], step: &mut dyn FnMut() -> io::Result<()>, progress: &mut dyn FnMut(u64, u64)) -> Result<(), Fail> {
    let io = |e: io::Error| Fail::Io(e.to_string());
    let size = |n: &str| fs::metadata(root.join(n)).ok().map(|m| m.len());
    // What a cut-off copy left on its way counts as free, and goes first.
    let left: Vec<PathBuf> = files::scan(root)
        .map_err(io)?
        .into_iter()
        .filter(|e| !e.dir && e.name.rsplit('/').next().is_some_and(|n| n.starts_with("CGNEW") && n.ends_with(".TMP")))
        .map(|e| root.join(e.name))
        .collect();
    let mut free = free + left.iter().filter_map(|p| fs::metadata(p).ok()).map(|m| storage::extra("", m.len(), None)).sum::<u64>();
    let mut todo: Vec<(usize, &PFile, &[u8])> = vec![];
    for (i, (f, d)) in plan.want.iter().zip(data).enumerate() {
        if d.len() as u64 != f.size || payload::sha256_hex(d) != f.sha256 {
            return Err(Fail::Damaged(f.name.clone()));
        }
        if size(&f.name) != Some(f.size) || files::read_drive(&root.join(&f.name)).map_or(true, |h| h != *d) {
            todo.push((i, f, d));
        }
    }
    let old = |f: &PFile| size(&f.name).filter(|_| f.name != LOADER).map_or(0, |s| storage::extra("", s, None));
    let new = |f: &PFile| storage::extra("", f.size, None);
    let gone: u64 = plan.remove.iter().filter_map(|n| size(n)).map(|s| storage::extra("", s, None)).sum();
    let mark = if size(RECORD).is_none() { 4096 } else { 0 };
    let need = mark + todo.iter().map(|(_, f, _)| new(f)).sum::<u64>();
    let back = gone + todo.iter().map(|(_, f, _)| old(f)).sum::<u64>();
    if need > free + back {
        return Err(Fail::NoSpace { need: need.saturating_sub(back), free });
    }
    let back_read: u64 = plan.want.iter().map(|f| f.size).sum();
    let total: u64 = (todo.iter().map(|(_, f, _)| f.size).sum::<u64>() * WRITE + back_read).max(1);
    let mut done = 0;
    progress(0, total);
    step().map_err(io)?;
    // The files that go are named too until they are gone: after a cut-off copy the next one still knows them as ours.
    let files = plan.record.files.iter().chain(&plan.remove).cloned().collect();
    write_record(root, &Record { writing: true, files, ..plan.record.clone() }).map_err(io)?;
    free = free.saturating_sub(mark);
    let puts: u64 = todo.iter().map(|(_, f, _)| new(f)).sum();
    // Files that go: last ("finish", once the new ones were read back), so a cut-off copy leaves the old CG100+ all its
    // parts, or first when their room is needed.
    let last = puts <= free;
    for p in left {
        step().map_err(io)?;
        fs::remove_file(p).map_err(io)?;
    }
    if !last {
        for n in &plan.remove {
            step().map_err(io)?;
            fs::remove_file(root.join(n)).map_err(io)?;
        }
        free += gone;
    }
    let mut write = |to: &Path, d: &[u8], step: &mut dyn FnMut() -> io::Result<()>| -> io::Result<()> {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        step()?;
        let mut f = files::create_drive(to)?;
        for c in d.chunks(256 << 10) {
            step()?;
            files::write_calc(&mut f, c)?;
            f.sync_data()?;
            done += c.len() as u64 * WRITE;
            progress(done, total);
        }
        f.sync_all()
    };
    let place = |tmp: &Path, f: &PFile, step: &mut dyn FnMut() -> io::Result<()>| -> io::Result<()> {
        let to = root.join(&f.name);
        if f.name == LOADER && to.exists() {
            step()?;
            files::write_drive(&root.join("mpm.bin.bak"), &files::read_drive(&to)?)?;
        }
        step()?;
        fs::rename(tmp, &to)
    };
    // The loader first: an older CG100+ runs under it, a newer CG100+ may not run under the old one.
    if puts <= free {
        // Room for old and new: the old CG100+ stays whole until every new file is there.
        for (i, f, d) in &todo {
            write(&root.join(tmp_name(&f.name, *i)), d, step).map_err(io)?;
        }
        storage::sync_dir(root);
        for (i, f, _) in &todo {
            place(&root.join(tmp_name(&f.name, *i)), f, step).map_err(io)?;
        }
    } else {
        for (k, (i, f, d)) in todo.iter().enumerate() {
            let was = old(f);
            // It fits only once other old files have gone, the last to be replaced first: the core. (2.0.0 wrote on into
            // the full drive: a big CGOS.g3a of 1.0 with giac in it is replaced last, and the new parts need its room.)
            for (_, g, _) in todo[k + 1..].iter().rev() {
                if new(f) <= free + was {
                    break;
                }
                let back = old(g);
                if back > 0 {
                    step().map_err(io)?;
                    fs::remove_file(root.join(&g.name)).map_err(io)?;
                    free += back;
                }
            }
            if new(f) <= free {
                let tmp = root.join(tmp_name(&f.name, *i));
                write(&tmp, d, step).map_err(io)?;
                place(&tmp, f, step).map_err(io)?;
            } else {
                write(&root.join(&f.name), d, step).map_err(io)?;
            }
            free = (free + was).saturating_sub(new(f));
        }
    }
    storage::sync_dir(root);
    Ok(())
}

/// Reads every file back (the caller has mounted the drive again), takes the old ones off and marks the record done.
/// `progress` goes on with put's count: bytes read back so far, of all of them.
pub fn finish(root: &Path, plan: &Plan, progress: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
    let (all, mut read) = (plan.want.iter().map(|f| f.size).sum::<u64>(), 0);
    for f in &plan.want {
        let d = files::read_drive(&root.join(&f.name)).map_err(|e| format!("{}: {e}", f.name))?;
        if payload::sha256_hex(&d) != f.sha256 {
            return Err(format!("{} reads back different", f.name));
        }
        read += f.size;
        progress(read, all);
    }
    for n in &plan.remove {
        match fs::remove_file(root.join(n)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("{n}: {e}")),
            _ => {}
        }
    }
    write_record(root, &plan.record).map_err(|e| e.to_string())?;
    storage::sync_dir(root);
    Ok(())
}

/// Test builds: `casio-unlocked copytest FOLDER` puts the app's own CG100+, then a game, on a mounted drive
/// (tools/usb-drive-test.py: one that takes no transfer over 4 KiB from Linux, as CASIO's OS does). "stop": before this
/// change to the drive "pull" is called (tools/drive-test.py: the drive goes away there).
#[cfg(feature = "fake-drive")]
pub fn copytest(root: &Path, stop: Option<usize>, pull: &mut dyn FnMut()) -> i32 {
    let t0 = std::time::Instant::now();
    let l = built_in();
    let on = OnCalc::default();
    let free = storage::free(root);
    let p = plan(&l, &picks(&l, &on, false, free), &on, false, false);
    let data = gather(Path::new("/nonexistent"), &p).expect("all files are in the app");
    let mut at = 0;
    let mut step = || {
        at += 1;
        if Some(at) == stop {
            pull();
        }
        Ok(())
    };
    let r = put(root, free, &p, &data, &mut step, &mut |_, _| {}).map_err(|e| format!("{e:?}"));
    println!("changes to the drive: {at}");
    println!("CG100+: {} files, {} bytes: {r:?} after {:.1} s", p.want.len(), data.iter().map(Vec::len).sum::<usize>(), t0.elapsed().as_secs_f32());
    let game = [storage::Copy { name: "CGDoom.g3a".into(), data: payload::get("CGDoom.g3a").expect("in the app") }];
    let g = storage::copy_all(root, &game, &mut |_, _| {}).map_err(|e| format!("{e:#}"));
    println!("game: {g:?}");
    let back = finish(root, &p, &mut |_, _| {});
    println!("read back: {back:?}");
    (r.is_err() || g.is_err() || back.is_err()) as i32
}

/// The bytes of everything in the plan, checked. Err: one that isn't here (it was fetched before this).
pub fn gather(dir: &Path, plan: &Plan) -> Result<Vec<Vec<u8>>, String> {
    let own = |f: &PFile| plan.answers.as_ref().filter(|_| f.name == ANSWERS).map(|a| a.clone().into_bytes());
    plan.want.iter().map(|f| own(f).or_else(|| bytes(dir, f)).ok_or_else(|| f.name.clone())).collect()
}

/// `casio-unlocked cgplus LIST`: reads a list as the window does (tools/release.sh runs it on a new one).
pub fn cli(args: &[String]) -> i32 {
    let Some(Ok(t)) = args.first().map(fs::read_to_string) else {
        eprintln!("casio-unlocked cgplus LIST");
        return 2;
    };
    match parse_list(&t) {
        Ok(l) => {
            println!("CG100+ {} {}", l.version, l.date);
            for f in l.parts.iter().flat_map(|p| &p.files).chain([&l.loader]) {
                println!("{} {} {} {}", f.sha256, f.size, f.name, if f.url.is_empty() { "-" } else { &f.url });
            }
            0
        }
        Err(e) => {
            eprintln!("not a usable list: {e:?}");
            1
        }
    }
}

/// Fetches on its own thread for the window.
pub enum Got {
    Progress(u64, u64),
    Done,
    Failed,
}

pub fn start_fetch(want: Vec<PFile>) -> std::sync::mpsc::Receiver<Got> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = fetch(&cache_dir(), &want, "=https", &mut |n, t| {
            let _ = tx.send(Got::Progress(n, t));
        });
        let _ = tx.send(match r {
            Ok(()) => Got::Done,
            Err(e) => {
                log::line(&format!("cg100+: fetch failed: {e}"));
                Got::Failed
            }
        });
    });
    rx
}

pub fn start_check() -> std::sync::mpsc::Receiver<Result<List, Net>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(ask_net(&cache_dir()));
    });
    rx
}
