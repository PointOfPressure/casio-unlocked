//! Copying every file off the calculator before a write that changes its storage layout, and back after it.
//!
//! Nothing may be erased unless `save` returned Ok: every file was read in full, twice with the same bytes,
//! written to the computer and read back from there. `put_back` checks the saved copies before it writes
//! anything, and reads every file back from the calculator.
//!
//! Reads and writes go 4 KiB at a time, past the computer's cache: CASIO's OS reports the wrong length for
//! bigger USB transfers (CG100-KNOWLEDGE 34), which Linux takes as an error. This is how the storage unlock
//! was tested (dd bs=4096 oflag=dsync).

use crate::payload::sha256_hex;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const IO: usize = 4096;
/// FAT cluster on a drive this size: what a file really takes.
const CLUSTER: u64 = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// From the drive's root, with '/' between folders.
    pub name: String,
    pub size: u64,
    /// Empty for a folder.
    pub sha: String,
    pub dir: bool,
}

/// A finished backup: every file of the calculator, on this computer.
#[derive(Clone, Debug)]
pub struct Saved {
    /// The folder shown to the user: "files" inside it holds the calculator's files as they were.
    pub folder: PathBuf,
    pub list: Vec<Entry>,
}

impl Saved {
    pub fn count(&self) -> usize {
        self.list.iter().filter(|e| !e.dir).count()
    }
    pub fn files(&self) -> PathBuf {
        self.folder.join("files")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// A file on the calculator can't be read, or came out different the second time. (file, why)
    Read(String, String),
    /// The computer can't hold the copy. (why)
    Computer(String),
    /// The saved copy of this file isn't what was saved any more.
    Changed(String),
    /// The files don't fit. Nothing was copied.
    NoSpace { need: u64, free: u64 },
    /// Writing to the calculator failed at this file, or it read back different.
    Write(String, String),
}

/// Folders that aren't the user's: @MainMem is the OS's window on main memory (it isn't in storage and can't
/// be written back), the rest are the computer's own.
fn skipped(name: &str) -> bool {
    ["@MAINMEM", "SYSTEM VOLUME INFORMATION", "$RECYCLE.BIN", ".FSEVENTSD", ".SPOTLIGHT-V100"].contains(&name.to_uppercase().as_str())
        || name.to_uppercase().starts_with(".TRASH")
}

/// Every file and folder on the drive, sorted, without hashes. mpm.bin first: it's the add-in menu, so a
/// restore that stops part way still leaves the jailbreak working.
pub fn scan(root: &Path) -> io::Result<Vec<Entry>> {
    fn walk(dir: &Path, at: &str, out: &mut Vec<Entry>) -> io::Result<()> {
        for e in fs::read_dir(dir)? {
            let e = e?;
            let n = e.file_name().into_string().map_err(|n| io::Error::other(format!("file name {n:?}")))?;
            if at.is_empty() && skipped(&n) {
                continue;
            }
            let name = format!("{at}{n}");
            let m = e.metadata()?;
            if m.is_dir() {
                out.push(Entry { name: name.clone(), size: 0, sha: String::new(), dir: true });
                walk(&e.path(), &format!("{name}/"), out)?;
            } else {
                out.push(Entry { name, size: m.len(), sha: String::new(), dir: false });
            }
        }
        Ok(())
    }
    let mut out = vec![];
    walk(root, "", &mut out)?;
    // A folder sorts before what's in it ("A" < "A/B").
    out.sort_by_key(|e| (!e.name.eq_ignore_ascii_case("mpm.bin"), e.name.clone()));
    Ok(out)
}

/// Space the list takes on the drive, in whole clusters.
pub fn need(list: &[Entry]) -> u64 {
    list.iter().map(|e| e.size.div_ceil(CLUSTER).max(1) * CLUSTER).sum()
}

#[repr(C, align(4096))]
struct Page([u8; IO]);

fn read_by(open: &fs::OpenOptions, p: &Path) -> io::Result<Vec<u8>> {
    let mut f = open.open(p)?;
    // (a Mac's word for reading past the cache; it has no such flag for opening)
    #[cfg(target_os = "macos")]
    unsafe {
        libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&f), libc::F_NOCACHE, 1)
    };
    let mut page = Box::new(Page([0; IO]));
    let mut out = vec![];
    loop {
        match f.read(&mut page.0)? {
            0 => return Ok(out),
            n => out.extend_from_slice(&page.0[..n]),
        }
        if out.len() % IO != 0 {
            return Ok(out); // the last piece; a direct read can't go on from here
        }
    }
}

/// The file as the drive holds it, not as the computer remembers it. Falls back to a normal read (a drive
/// that doesn't take direct reads, or one bad transfer).
pub fn read_drive(p: &Path) -> io::Result<Vec<u8>> {
    let mut direct = fs::OpenOptions::new();
    direct.read(true);
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut direct, libc::O_DIRECT);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut direct, 0x2000_0000); // FILE_FLAG_NO_BUFFERING
    read_by(&direct, p).or_else(|_| read_by(fs::OpenOptions::new().read(true), p))
}

/// A file on the calculator to write into, with `write_calc`. On Linux every write is on the drive before it returns.
pub fn create_drive(p: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_DSYNC);
    o.open(p)
}

/// Writes on. Linux: 4 KiB at a time. CASIO's OS answers a longer transfer with the wrong "left over" count, which
/// Linux believes and Windows doesn't: "Input/output error (os error 5)" on every calculator whose OS isn't our
/// 15 MB one (that one has it fixed). Every such copy but one stopped there, 26 and 27 Dec 2026.
pub fn write_calc(f: &mut fs::File, d: &[u8]) -> io::Result<()> {
    for c in d.chunks(if cfg!(target_os = "linux") { IO } else { d.len().max(1) }) {
        f.write_all(c)?;
    }
    Ok(())
}

pub fn write_drive(p: &Path, d: &[u8]) -> io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_DSYNC);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut o, 0x8000_0000); // FILE_FLAG_WRITE_THROUGH
    let mut f = o.open(p)?;
    for c in d.chunks(IO) {
        f.write_all(c)?;
    }
    f.sync_all()
}

/// "Calculator files 2026-12-09 22-04" in `under`, with a number after it if that's taken.
fn new_folder(under: &Path, stamp: &str) -> io::Result<PathBuf> {
    for n in 1..1000 {
        let name = if n == 1 { format!("Calculator files {stamp}") } else { format!("Calculator files {stamp} ({n})") };
        let p = under.join(name);
        if !p.exists() {
            fs::create_dir_all(p.join("files"))?;
            return Ok(p);
        }
    }
    Err(io::Error::other("too many backup folders"))
}

/// Where backups go: "Casio Unlocked" in the user's Documents (their home folder if there's none).
pub fn place() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = if cfg!(windows) { var("USERPROFILE") } else { var("HOME") }.unwrap_or_else(std::env::temp_dir);
    #[cfg(target_os = "linux")]
    if let Ok(o) = std::process::Command::new("xdg-user-dir").arg("DOCUMENTS").output() {
        let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
        if p.is_dir() {
            return p.join("Casio Unlocked");
        }
    }
    let docs = [home.join("Documents"), home.join("OneDrive").join("Documents")];
    docs.into_iter().find(|d| d.is_dir()).unwrap_or(home).join("Casio Unlocked")
}

const README: &str = "These are the files from your calculator, copied by Casio Unlocked before it wrote an OS that keeps its
storage in another way. Casio Unlocked puts them back by itself after the write.

If it didn't (it was closed, or stopped):
1. Plug in the calculator and choose USB Flash on its screen.
2. Copy everything inside the \"files\" folder onto the calculator's drive.
3. Eject the drive, then unplug the cable.
";

/// Copies every file on the drive at `root` into a new folder under `under`. Ok only if all of it is safely
/// there. `progress`: bytes done, bytes in all (each file is read twice).
pub fn save(root: &Path, under: &Path, stamp: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<Saved, Fail> {
    let mut list = scan(root).map_err(|e| Fail::Read("the file list".into(), e.to_string()))?;
    let pc = |e: io::Error| Fail::Computer(e.to_string());
    let folder = new_folder(under, stamp).map_err(pc)?;
    let files = folder.join("files");
    let all = list.iter().map(|e| e.size * 2).sum::<u64>().max(1);
    let mut done = 0;
    for e in &mut list {
        let to = files.join(&e.name);
        if e.dir {
            fs::create_dir_all(&to).map_err(pc)?;
            continue;
        }
        let d = read_drive(&root.join(&e.name)).map_err(|x| Fail::Read(e.name.clone(), x.to_string()))?;
        if d.len() as u64 != e.size {
            return Err(Fail::Read(e.name.clone(), format!("{} of {} bytes", d.len(), e.size)));
        }
        let mut f = fs::File::create(&to).map_err(pc)?;
        f.write_all(&d).and_then(|_| f.sync_all()).map_err(pc)?;
        drop(f);
        e.sha = sha256_hex(&d);
        done += e.size;
        progress(done, all);
    }
    // Again from both sides: what the calculator gives now, and what the computer kept.
    for e in list.iter().filter(|e| !e.dir) {
        let d = read_drive(&root.join(&e.name)).map_err(|x| Fail::Read(e.name.clone(), x.to_string()))?;
        if sha256_hex(&d) != e.sha {
            return Err(Fail::Read(e.name.clone(), "it read differently the second time".into()));
        }
        if fs::read(files.join(&e.name)).map_err(pc)? != d {
            return Err(Fail::Computer(format!("{} didn't read back the same", e.name)));
        }
        done += e.size;
        progress(done, all);
    }
    let now = scan(root).map_err(|e| Fail::Read("the file list".into(), e.to_string()))?;
    if now.iter().map(|e| (&e.name, e.size)).ne(list.iter().map(|e| (&e.name, e.size))) {
        return Err(Fail::Read("the file list".into(), "it changed while copying".into()));
    }
    let mut notes = String::from(README);
    notes += "\nEach file's size and SHA-256:\n";
    for e in list.iter().filter(|e| !e.dir) {
        notes += &format!("{:>9}  {}  {}\n", e.size, e.sha, e.name);
    }
    fs::write(folder.join("READ ME.txt"), notes).map_err(pc)?;
    Ok(Saved { folder, list })
}

/// Copies a backup onto the drive at `root` with `free` bytes free, in the list's order (mpm.bin first).
/// Files already there byte for byte are left alone, so pressing it again carries on after a stop.
/// `reread` makes the drive forget what was cached and gives its root again (storage::reread).
pub fn put_back(
    s: &Saved,
    root: &Path,
    free: u64,
    reread: &mut dyn FnMut() -> anyhow::Result<PathBuf>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Fail> {
    let from = s.files();
    let mut todo = vec![];
    let mut need = 0;
    for e in &s.list {
        let to = root.join(&e.name);
        if e.dir {
            todo.push((e, vec![]));
            need += if to.is_dir() { 0 } else { CLUSTER };
            continue;
        }
        let d = fs::read(from.join(&e.name)).map_err(|_| Fail::Changed(e.name.clone()))?;
        if sha256_hex(&d) != e.sha {
            return Err(Fail::Changed(e.name.clone()));
        }
        let old = fs::metadata(&to).ok().map(|m| m.len());
        if old == Some(e.size) && read_drive(&to).is_ok_and(|b| b == d) {
            continue;
        }
        let had = old.map_or(0, |o| o.div_ceil(CLUSTER) * CLUSTER);
        need += (e.size.div_ceil(CLUSTER).max(1) * CLUSTER).saturating_sub(had);
        todo.push((e, d));
    }
    if need > free {
        return Err(Fail::NoSpace { need, free });
    }
    let all = todo.iter().map(|(e, _)| e.size).sum::<u64>().max(1);
    let mut done = 0;
    for (e, d) in &todo {
        let to = root.join(&e.name);
        let r = if e.dir { fs::create_dir_all(&to) } else { write_drive(&to, d) };
        r.map_err(|x| Fail::Write(e.name.clone(), x.to_string()))?;
        done += e.size;
        progress(done, all);
    }
    let root = reread().map_err(|x| Fail::Write("the last file".into(), x.to_string()))?;
    for (e, d) in todo.iter().filter(|(e, _)| !e.dir) {
        let back = read_drive(&root.join(&e.name)).map_err(|x| Fail::Write(e.name.clone(), x.to_string()))?;
        if back != *d {
            return Err(Fail::Write(e.name.clone(), "it didn't read back the same".into()));
        }
    }
    Ok(())
}
