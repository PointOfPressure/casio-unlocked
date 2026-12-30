//! The calc's FAT drive in USB Flash mode (4.7 MB, or 15 MB with the storage unlock): find it, copy files, eject and power it off.

use crate::files;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// Linux: /dev/sdX1 (or /dev/sdX). Windows: "E:".
    pub dev: String,
    /// Linux: /dev/sdX. Windows: same as dev.
    pub disk: String,
    pub size: u64,
}

#[cfg(not(target_os = "macos"))]
const MIN: u64 = 3_000_000;
// Storage-unlocked calcs have a bigger drive (8.4 MB seen); the CASIO vendor id check keeps USB sticks out.
#[cfg(not(target_os = "macos"))]
const MAX: u64 = 16_000_000;

pub struct Copy {
    pub name: String,
    pub data: Vec<u8>,
}

/// Counted per file in whole 4 KiB clusters, which is at least what FAT gives it on a drive this size.
const CLUSTER: u64 = 4096;

fn clusters(n: u64) -> u64 {
    n.div_ceil(CLUSTER).max(1) * CLUSTER
}

/// Extra drive space `name` takes when written over a file of `old` bytes (None: no file there).
/// Overwriting frees the old file's clusters, except mpm.bin, whose old copy is kept as mpm.bin.bak.
pub fn extra(name: &str, new: u64, old: Option<u64>) -> u64 {
    match old {
        Some(o) if name != "mpm.bin" => clusters(new).saturating_sub(clusters(o)),
        _ => clusters(new),
    }
}

/// Bytes still needed on the drive for `files`. Files already there byte for byte cost nothing.
pub fn bytes_needed(root: &Path, files: &[Copy]) -> u64 {
    files
        .iter()
        .filter(|f| !files::read_drive(&root.join(&f.name)).is_ok_and(|d| d == f.data))
        .map(|f| extra(&f.name, f.data.len() as u64, fs::metadata(root.join(&f.name)).ok().map(|m| m.len())))
        .sum()
}

/// Copies files to the drive root. Identical files are left alone; a different mpm.bin is kept as mpm.bin.bak.
pub fn copy_all(root: &Path, files: &[Copy], progress: &mut dyn FnMut(usize, usize)) -> anyhow::Result<()> {
    for (i, f) in files.iter().enumerate() {
        let dst = root.join(&f.name);
        if files::read_drive(&dst).is_ok_and(|d| d == f.data) {
            progress(i + 1, files.len());
            continue;
        }
        if f.name == "mpm.bin" && dst.exists() {
            let bak = root.join("mpm.bin.bak");
            let _ = fs::remove_file(&bak);
            fs::rename(&dst, &bak)?;
        }
        let mut out = files::create_drive(&dst)?;
        files::write_calc(&mut out, &f.data)?;
        out.sync_all()?;
        drop(out);
        anyhow::ensure!(files::read_drive(&dst)? == f.data, "{} did not read back the same", f.name);
        progress(i + 1, files.len());
    }
    sync_dir(root);
    Ok(())
}

/// Test builds: what CU_FAKE_USB's file says is plugged in.
#[cfg(feature = "fake-drive")]
pub fn fake_usb() -> Option<String> {
    let f = std::env::var("CU_FAKE_USB").ok()?;
    Some(fs::read_to_string(f).unwrap_or_default().trim().to_string())
}

/// Test builds: the size of the made-up drive in this folder ("flash SIZE FOLDER").
#[cfg(feature = "fake-drive")]
fn fake_size(root: &Path) -> Option<u64> {
    let now = fake_usb()?;
    let (size, dir) = now.strip_prefix("flash ")?.split_once(' ')?;
    (Path::new(dir) == root).then(|| size.parse().ok())?
}

// ------------------------------------------------------------------------- Linux

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn rd(dir: &Path, name: &str) -> Option<String> {
        fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string())
    }

    fn is_casio(block: &Path) -> bool {
        let Ok(mut d) = fs::canonicalize(block.join("device")) else { return false };
        while d.as_os_str().len() > 1 {
            if d.join("idVendor").exists() {
                return rd(&d, "idVendor").as_deref() == Some("07cf");
            }
            match d.parent() {
                Some(p) => d = p.to_path_buf(),
                None => break,
            }
        }
        false
    }

    fn fstype(dev: &str) -> String {
        Command::new("lsblk")
            .args(["-no", "FSTYPE", dev])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    pub fn find() -> Option<Drive> {
        let d = find_drive();
        if d.is_none() {
            *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = None; // unplugged: the helper may ask again next time
        }
        d
    }

    fn find_drive() -> Option<Drive> {
        // test builds only (--features fake-drive): a loop device with a FAT image stands in for the calc
        #[cfg(feature = "fake-drive")]
        if let Ok(dev) = std::env::var("CU_FAKE_DRIVE") {
            return Some(Drive { disk: dev.clone(), dev, size: 4766208 });
        }
        if crate::payload::STANDIN {
            return None;
        }
        let mut blocks: Vec<_> = fs::read_dir("/sys/block").ok()?.flatten().map(|e| e.path()).collect();
        blocks.sort();
        for b in blocks {
            if !is_casio(&b) {
                continue;
            }
            let disk = format!("/dev/{}", b.file_name()?.to_string_lossy());
            let sectors = |p: &Path| rd(p, "size").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) * 512;
            // The first partition if there is one, else the whole disk.
            let mut parts: Vec<_> = fs::read_dir(&b)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("partition").exists())
                .collect();
            parts.sort();
            let (dev, size) = match parts.first() {
                Some(p) => (format!("/dev/{}", p.file_name()?.to_string_lossy()), sectors(p)),
                None => (disk.clone(), sectors(&b)),
            };
            if !(MIN..=MAX).contains(&size) {
                continue;
            }
            let t = fstype(&dev);
            if !t.is_empty() && t != "vfat" {
                continue;
            }
            return Some(Drive { dev, disk, size });
        }
        None
    }

    fn unoctal(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = vec![];
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 4 <= b.len() && b[i + 1..i + 4].iter().all(u8::is_ascii_digit) {
                out.push(u8::from_str_radix(&s[i + 1..i + 4], 8).unwrap_or(b'?'));
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    pub fn mount_point(d: &Drive) -> Option<PathBuf> {
        let real = fs::canonicalize(&d.dev).ok()?;
        fs::read_to_string("/proc/mounts").ok()?.lines().find_map(|l| {
            let mut it = l.split(' ');
            let (src, dst) = (it.next()?, it.next()?);
            (fs::canonicalize(src).ok()? == real).then(|| PathBuf::from(unoctal(dst)))
        })
    }

    /// Where the root helper mounts the drive when UDisks won't (Sargal, CachyOS 16 Dec: "is not a mountable
    /// filesystem": UDisks/blkid didn't take the calc's FAT, the kernel's vfat does).
    const OWN: &str = "/run/casio-unlocked";
    /// The drive the helper already failed on (password cancelled, mount refused): not asked again until unplugged,
    /// so the 6-second drive retry doesn't pop up a password prompt over and over.
    static ASKED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    fn ours(p: &Path) -> bool {
        p.starts_with(OWN)
    }

    fn ids() -> String {
        format!("{}:{}", unsafe { libc::getuid() }, unsafe { libc::getgid() })
    }

    /// `pkexec self --helper storage-ACTION`: one password prompt; the helper only ever touches the drive find() gives it.
    fn helper(action: &str) -> anyhow::Result<()> {
        let exe = std::env::current_exe()?;
        crate::log::line(&format!("storage: {action} through the helper (pkexec)"));
        let o = Command::new("pkexec").arg(&exe).args(["--helper", &format!("storage-{action}")]).output()?;
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            crate::log::line(l.strip_prefix("note ").unwrap_or(l));
        }
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        crate::log::line(&format!("storage helper exited: {:?} {err}", o.status.code()));
        anyhow::ensure!(o.status.success(), "{}", if err.is_empty() { "the password prompt was closed".into() } else { err });
        Ok(())
    }

    pub fn mount(d: &Drive) -> anyhow::Result<PathBuf> {
        if let Some(p) = mount_point(d) {
            return Ok(p);
        }
        let o = Command::new("udisksctl").args(["mount", "-b", &d.dev]).output()?;
        if let Some(p) = mount_point(d) {
            return Ok(p);
        }
        let why = String::from_utf8_lossy(&o.stderr).trim().to_string();
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if asked.as_deref() == Some(d.dev.as_str()) {
            anyhow::bail!("Couldn't open the calculator's storage: {why}. Unplug the cable and plug it back in to try again.");
        }
        crate::log::line(&format!("storage: udisksctl mount failed ({why})"));
        match helper(&format!("mount:{}", ids())) {
            Ok(()) => match mount_point(d) {
                Some(p) => {
                    crate::log::line(&format!("storage: mounted by the helper at {}", p.display()));
                    Ok(p)
                }
                None => {
                    *asked = Some(d.dev.clone());
                    anyhow::bail!("Couldn't open the calculator's storage: the helper's mount didn't show up. Unplug the cable and plug it back in to try again.")
                }
            },
            Err(e) => {
                *asked = Some(d.dev.clone());
                anyhow::bail!("Couldn't open the calculator's storage: {why}; mounting it directly failed too: {e}. Unplug the cable and plug it back in to try again.")
            }
        }
    }

    /// `casio-unlocked drivetest`: find, mount (UDisks or the helper), list, re-read, eject. Writes nothing.
    pub fn drivetest() -> i32 {
        crate::log::start("drivetest");
        let Some(d) = find() else {
            println!("No calculator drive found. Plug the calculator in and choose USB Flash on it.");
            return 1;
        };
        println!("drive: {} ({} bytes)", d.dev, d.size);
        crate::log::line(&format!("drivetest: drive {d:?}"));
        let step = |what: &str, r: anyhow::Result<PathBuf>| -> Option<PathBuf> {
            match r {
                Ok(p) => {
                    let n = fs::read_dir(&p).map(|r| r.count()).unwrap_or(0);
                    let msg = format!("{what}: {} ({n} files, {} bytes free)", p.display(), free(&p));
                    println!("{msg}");
                    crate::log::line(&format!("drivetest: {msg}"));
                    Some(p)
                }
                Err(e) => {
                    println!("{what} failed: {e}");
                    crate::log::line(&format!("drivetest: {what} failed: {e}"));
                    None
                }
            }
        };
        if step("mounted", mount(&d)).is_none() || step("read again", reread(&d)).is_none() {
            return 1;
        }
        match eject(&d) {
            Ok(()) => println!("ejected: safe to unplug"),
            Err(e) => {
                println!("eject failed: {e}");
                return 1;
            }
        }
        crate::log::line("drivetest: passed");
        println!("passed (details in casio-unlocked.log)");
        0
    }

    /// Unmounts with whatever mounted it: UDisks, or the helper (its mounts are under /run/casio-unlocked).
    fn unmount(d: &Drive) -> anyhow::Result<bool> {
        match mount_point(d) {
            None => Ok(false),
            Some(p) if ours(&p) => helper("umount").map(|_| true),
            Some(_) => {
                let o = Command::new("udisksctl").args(["unmount", "-b", &d.dev]).output()?;
                if !o.status.success() {
                    anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
                }
                Ok(false)
            }
        }
    }

    /// Root side (`--helper storage-mount:UID:GID | storage-remount:UID:GID | storage-umount`). Acts only on the
    /// CASIO drive find() sees (vendor 07cf, 3-16 MB), mounts only under /run/casio-unlocked, unmounts only its own.
    pub fn root_storage(arg: &str) -> i32 {
        let r = (|| -> anyhow::Result<()> {
            let d = find_drive().ok_or_else(|| anyhow::anyhow!("no calculator drive found"))?;
            let name = Path::new(&d.dev).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = Path::new(OWN).join(&name);
            let (act, rest) = arg.split_once(':').unwrap_or((arg, ""));
            let run = |c: &mut Command| -> anyhow::Result<()> {
                let o = c.output()?;
                anyhow::ensure!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr).trim());
                Ok(())
            };
            if act == "umount" || act == "remount" {
                if let Some(p) = mount_point(&d) {
                    anyhow::ensure!(ours(&p), "{} is mounted at {}, not by Casio Unlocked", d.dev, p.display());
                    unsafe { libc::sync() };
                    run(Command::new("umount").arg(&p))?;
                    let _ = fs::remove_dir(&p);
                    crate::log::line(&format!("unmounted {}", p.display()));
                }
            }
            if act == "mount" || act == "remount" {
                if mount_point(&d).is_some() {
                    return Ok(());
                }
                let (u, g) = rest.split_once(':').ok_or_else(|| anyhow::anyhow!("no uid:gid"))?;
                let (u, g) = (u.parse::<u32>()?, g.parse::<u32>()?);
                fs::create_dir_all(&dir)?;
                let opts = format!("uid={u},gid={g},utf8,shortname=mixed,flush,nosuid,nodev,noexec");
                run(Command::new("mount").args(["-t", "vfat", "-o", &opts, &d.dev]).arg(&dir))?;
                crate::log::line(&format!("mounted {} at {} (vfat, {opts})", d.dev, dir.display()));
            }
            anyhow::ensure!(matches!(act, "mount" | "remount" | "umount"), "unknown storage action {act}");
            Ok(())
        })();
        match r {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        }
    }

    pub fn free(root: &Path) -> u64 {
        let c = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).unwrap();
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return 0;
        }
        s.f_bavail as u64 * s.f_frsize as u64
    }

    /// The file system's own size, which tells the storage layouts apart (layout::Layout::from_drive).
    pub fn total(root: &Path) -> u64 {
        let c = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).unwrap();
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return 0;
        }
        s.f_blocks as u64 * s.f_frsize as u64
    }

    pub fn eject(d: &Drive) -> anyhow::Result<()> {
        unsafe { libc::sync() };
        let own = unmount(d)?;
        let o = Command::new("udisksctl").args(["power-off", "-b", &d.disk]).output()?;
        if !o.status.success() {
            let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if own {
                // UDisks wouldn't take this drive at all; it is unmounted and synced, so unplugging is safe
                crate::log::line(&format!("storage: power-off refused after the helper's unmount ({e}); safe to unplug"));
                return Ok(());
            }
            anyhow::bail!("{e}");
        }
        Ok(())
    }

    pub fn sync_dir(_root: &Path) {
        unsafe { libc::sync() };
    }

    /// Unmounts and mounts again, so what's read next comes from the calculator, not the page cache.
    pub fn reread(d: &Drive) -> anyhow::Result<PathBuf> {
        unsafe { libc::sync() };
        if mount_point(d).is_some_and(|p| ours(&p)) {
            // one password prompt for unmount + mount
            helper(&format!("remount:{}", ids()))?;
            return mount_point(d).ok_or_else(|| anyhow::anyhow!("Couldn't open the calculator's storage again after the remount"));
        }
        unmount(d)?;
        mount(d)
    }
}

#[cfg(windows)]
#[path = "storage_win.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "storage_mac.rs"]
mod imp;

/// Windows: the copy is read back through the file system (after FlushFileBuffers); no remount.
#[cfg(windows)]
use imp::mount as again;
#[cfg(not(windows))]
use imp::reread as again;

pub use imp::sync_dir;
#[cfg(all(windows, feature = "fake-drive"))]
pub(crate) use imp::volume_number;
#[cfg(target_os = "linux")]
pub use imp::{drivetest, root_storage};

// What the app calls. In test builds CU_FAKE_USB's folder stands in for the drive, on every system alike.

pub fn find() -> Option<Drive> {
    #[cfg(feature = "fake-drive")]
    if let Some(now) = fake_usb() {
        let (size, dir) = now.strip_prefix("flash ")?.split_once(' ')?;
        return Some(Drive { disk: dir.into(), dev: dir.into(), size: size.parse().ok()? });
    }
    imp::find()
}

pub fn mount(d: &Drive) -> anyhow::Result<std::path::PathBuf> {
    #[cfg(feature = "fake-drive")]
    if fake_size(Path::new(&d.dev)).is_some() {
        return Ok(d.dev.clone().into());
    }
    imp::mount(d)
}

/// Mounted again where the system can, so what's read next comes from the calculator.
pub fn reread(d: &Drive) -> anyhow::Result<std::path::PathBuf> {
    #[cfg(feature = "fake-drive")]
    if fake_size(Path::new(&d.dev)).is_some() {
        return Ok(d.dev.clone().into());
    }
    again(d)
}

pub fn free(root: &Path) -> u64 {
    #[cfg(feature = "fake-drive")]
    if let Some(size) = fake_size(root) {
        let used: u64 = files::scan(root).unwrap_or_default().iter().map(|e| extra("", e.size, None)).sum();
        return size.saturating_sub(used);
    }
    imp::free(root)
}

/// The file system's own size, which tells the storage layouts apart (layout::Layout::from_drive).
pub fn total(root: &Path) -> u64 {
    #[cfg(feature = "fake-drive")]
    if let Some(size) = fake_size(root) {
        return size;
    }
    imp::total(root)
}

/// Err: it is still there and something holds it. One that has gone by itself (the cable was pulled once the copy was read
/// back) needs no ejecting: "Couldn't eject" with a button that can never work helped nobody.
pub fn eject(d: &Drive) -> anyhow::Result<()> {
    #[cfg(feature = "fake-drive")]
    if fake_usb().is_some() {
        return Ok(()); // a folder has no power to turn off
    }
    imp::eject(d).or_else(|e| {
        if imp::find().is_some_and(|now| now.dev == d.dev) {
            return Err(e);
        }
        crate::log::line(&format!("eject: {e}; the drive has gone by itself"));
        Ok(())
    })
}
