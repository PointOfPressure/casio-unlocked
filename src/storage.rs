//! The calc's FAT drive in USB Flash mode (4.7 MB, or 15 MB with the storage unlock): find it, copy files, eject and power it off.

use std::fs;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// Linux: /dev/sdX1 (or /dev/sdX). Windows: "E:".
    pub dev: String,
    /// Linux: /dev/sdX. Windows: same as dev.
    pub disk: String,
    pub size: u64,
}

const MIN: u64 = 3_000_000;
// Storage-unlocked calcs have a bigger drive (8.4 MB seen); the CASIO vendor id check keeps USB sticks out.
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
        .filter(|f| !fs::read(root.join(&f.name)).is_ok_and(|d| d == f.data))
        .map(|f| extra(&f.name, f.data.len() as u64, fs::metadata(root.join(&f.name)).ok().map(|m| m.len())))
        .sum()
}

/// Copies files to the drive root. Identical files are left alone; a different mpm.bin is kept as mpm.bin.bak.
pub fn copy_all(root: &Path, files: &[Copy], progress: &mut dyn FnMut(usize, usize)) -> anyhow::Result<()> {
    for (i, f) in files.iter().enumerate() {
        let dst = root.join(&f.name);
        if fs::read(&dst).is_ok_and(|d| d == f.data) {
            progress(i + 1, files.len());
            continue;
        }
        if f.name == "mpm.bin" && dst.exists() {
            let bak = root.join("mpm.bin.bak");
            let _ = fs::remove_file(&bak);
            fs::rename(&dst, &bak)?;
        }
        let mut out = fs::File::create(&dst)?;
        out.write_all(&f.data)?;
        out.sync_all()?;
        drop(out);
        anyhow::ensure!(fs::read(&dst)? == f.data, "{} did not read back the same", f.name);
        progress(i + 1, files.len());
    }
    sync_dir(root);
    Ok(())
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

    pub fn mount(d: &Drive) -> anyhow::Result<PathBuf> {
        if let Some(p) = mount_point(d) {
            return Ok(p);
        }
        let o = Command::new("udisksctl").args(["mount", "-b", &d.dev]).output()?;
        if let Some(p) = mount_point(d) {
            return Ok(p);
        }
        anyhow::bail!("Couldn't open the calculator's storage: {}", String::from_utf8_lossy(&o.stderr).trim())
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
        if mount_point(d).is_some() {
            let o = Command::new("udisksctl").args(["unmount", "-b", &d.dev]).output()?;
            if !o.status.success() {
                anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
            }
        }
        let o = Command::new("udisksctl").args(["power-off", "-b", &d.disk]).output()?;
        if !o.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(())
    }

    pub fn sync_dir(_root: &Path) {
        unsafe { libc::sync() };
    }

    /// Unmounts and mounts again, so what's read next comes from the calculator, not the page cache.
    pub fn reread(d: &Drive) -> anyhow::Result<PathBuf> {
        unsafe { libc::sync() };
        if mount_point(d).is_some() {
            let o = Command::new("udisksctl").args(["unmount", "-b", &d.dev]).output()?;
            if !o.status.success() {
                anyhow::bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
            }
        }
        mount(d)
    }
}

#[cfg(windows)]
#[path = "storage_win.rs"]
mod imp;

pub use imp::{eject, find, free, mount, sync_dir, total};

/// Windows: the copy is read back through the file system (after FlushFileBuffers); no remount.
#[cfg(windows)]
pub fn reread(d: &Drive) -> anyhow::Result<std::path::PathBuf> {
    mount(d)
}
#[cfg(target_os = "linux")]
pub use imp::reread;
