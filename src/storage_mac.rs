// Mac storage: find the 4.5 MB FAT volume at /Volumes and handle it via diskutil/statvfs
use super::Drive;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::fs;
use anyhow::anyhow;

const MIN: u64 = 3_000_000;
// The 15 MB unlock makes the drive about 15,055,872 bytes. Keep the upper bound below a real USB stick.
const MAX: u64 = 16_000_000;

fn is_msdos_mounted_at(p: &Path) -> bool {
    // diskutil info returns File System Personality: MS-DOS FAT32 etc.
    if let Ok(out) = Command::new("diskutil").args(["info", "-plist", &p.to_string_lossy()]).output() {
        let s = String::from_utf8_lossy(&out.stdout);
        return s.contains("MS-DOS") || s.contains("FAT");
    }
    // Fallback: try statfs fstype
    if let Ok(out) = Command::new("stat").args(["-f", "%T", &p.to_string_lossy()]).output() {
        let t = String::from_utf8_lossy(&out.stdout).trim().to_lowercase();
        return t.contains("msdos") || t.contains("fat") || t.contains("vfat");
    }
    false
}

fn volume_size(p: &Path) -> Option<u64> {
    // Use statvfs f_blocks * f_frsize, or diskutil
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0 {
        let size = s.f_blocks as u64 * s.f_frsize as u64;
        if size != 0 { return Some(size); }
    }
    // Fallback via diskutil info
    let out = Command::new("diskutil").args(["info", &p.to_string_lossy()]).output().ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    for line in txt.lines() {
        if line.contains("Disk Size:") || line.contains("Volume Total Space:") {
            // e.g. "Disk Size:               4.5 MB (4718592 Bytes) (exactly 9216 512-Byte-Units)"
            if let Some(b) = line.split('(').nth(1) {
                if let Some(n) = b.split_whitespace().next() {
                    if let Ok(v) = n.parse::<u64>() { return Some(v); }
                }
            }
        }
        if line.contains("Volume Free Space:") { continue; }
    }
    None
}

fn device_for_volume(p: &Path) -> Option<String> {
    // diskutil info -plist gives DeviceNode: /dev/disk4s1
    if let Ok(out) = Command::new("diskutil").args(["info", "-plist", &p.to_string_lossy()]).output() {
        let s = String::from_utf8_lossy(&out.stdout);
        for line in s.lines() {
            if line.contains("<key>DeviceNode</key>") {
                // next line is <string>/dev/disk4s1</string>
                continue;
            }
            if line.contains("/dev/disk") {
                if let Some(start) = line.find("/dev/disk") {
                    let rest = &line[start..];
                    if let Some(end) = rest.find('<') {
                        return Some(rest[..end].to_string());
                    }
                    return Some(rest.trim().to_string());
                }
            }
        }
    }
    // Fallback: try diskutil info without plist
    if let Ok(out) = Command::new("diskutil").args(["info", &p.to_string_lossy()]).output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines() {
            if line.trim_start().starts_with("Device Node:") {
                if let Some(v) = line.split(':').nth(1) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

fn disk_for_partition(dev: &str) -> String {
    // /dev/disk4s1 -> /dev/disk4
    if let Some(s) = dev.rsplit_once('s') {
        // check that suffix after s is digits
        if s.1.chars().all(|c| c.is_ascii_digit()) && s.1.len() > 0 {
            return s.0.to_string();
        }
    }
    dev.to_string()
}

pub fn find() -> Option<Drive> {
    // A 4.7/15 MB FAT volume alone is not enough: a small USB stick must never be treated as the calculator.
    if crate::payload::STANDIN || !crate::mac::casio_products().iter().any(|p| p == "6103") {
        return None;
    }
    let volumes = fs::read_dir("/Volumes").ok()?;
    for entry in volumes.flatten() {
        let p = entry.path();
        if !p.is_dir() { continue; }
        // Skip system volumes
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else { continue; };
        if name == "Macintosh HD" || name.starts_with(".") { continue; }
        // One unreadable volume must not stop the scan. The calculator is 4.7 or 15 MB.
        let Some(size) = volume_size(&p) else { continue; };
        if !(MIN..=MAX).contains(&size) { continue; }
        // Check FS is FAT/MSDOS - but be lenient if size matches (calculator's volume is always FAT)
        // If we can get device, use it; otherwise synthesize
        let dev = device_for_volume(&p).unwrap_or_else(|| format!("/dev/disk_{}", name));
        let disk = disk_for_partition(&dev);
        // If we found a plausible Casio volume, return it. Prefer FAT check but accept size match alone
        // to handle cases where diskutil is slow.
        if is_msdos_mounted_at(&p) || (MIN..=MAX).contains(&size) {
            return Some(Drive { dev, disk, size });
        }
    }
    // Fallback: try diskutil list to find 4-5 MB MS-DOS volumes
    if let Ok(out) = Command::new("diskutil").arg("list").output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines() {
            // Look for something like: "4:                  MS-DOS FAT32 4.5 MB"
            if (line.contains("MS-DOS") || line.contains("FAT")) && line.contains("MB") {
                // Try to extract device like /dev/disk4s1 is in previous lines, but this is fragile.
                // Instead, just scan /Volumes again with looser check - we already did.
            }
        }
    }
    None
}

pub fn mount_point(d: &Drive) -> Option<PathBuf> {
    // On macOS the volume is already mounted at /Volumes/* if find() succeeded.
    // Try to find which /Volumes entry corresponds to this Drive.
    if let Ok(volumes) = fs::read_dir("/Volumes") {
        for entry in volumes.flatten() {
            let p = entry.path();
            if let Some(dev) = device_for_volume(&p) {
                if dev == d.dev {
                    return Some(p);
                }
            }
            // Fallback: match by size
            if let Some(sz) = volume_size(&p) {
                if sz == d.size && is_msdos_mounted_at(&p) {
                    return Some(p);
                }
            }
        }
    }
    // Fallback: if Drive.dev looks like a /Volumes path, use it
    let p = PathBuf::from(&d.dev);
    if p.starts_with("/Volumes") && p.exists() { return Some(p); }
    None
}

pub fn mount(d: &Drive) -> anyhow::Result<PathBuf> {
    if let Some(p) = mount_point(d) {
        return Ok(p);
    }
    // Try diskutil mount
    let out = Command::new("diskutil").args(["mount", &d.dev]).output()
        .map_err(|e| anyhow!("diskutil mount {}: {}", d.dev, e))?;
    if let Some(p) = mount_point(d) {
        return Ok(p);
    }
    // Try to find newly mounted volume after diskutil
    if let Some(p) = find().and_then(|nd| mount_point(&nd)) {
        return Ok(p);
    }
    anyhow::bail!("Couldn't mount {}: {}", d.dev, String::from_utf8_lossy(&out.stderr).trim())
}

pub fn free(root: &Path) -> u64 {
    let c = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).unwrap();
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

pub fn total(root: &Path) -> u64 {
    let c = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).unwrap();
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_blocks as u64 * s.f_frsize as u64
}

pub fn eject(d: &Drive) -> anyhow::Result<()> {
    // Sync first
    sync_dir(Path::new(&d.dev));
    if let Some(mnt) = mount_point(d) {
        let out = Command::new("diskutil").args(["unmount", &mnt.to_string_lossy()]).output()
            .map_err(|e| anyhow!("diskutil unmount: {}", e))?;
        if !out.status.success() {
            // Try eject directly if unmount failed
            let msg = String::from_utf8_lossy(&out.stderr);
            if !msg.contains("not mounted") {
                // Not fatal, try eject anyway
            }
        }
    }
    let out = Command::new("diskutil").args(["eject", &d.disk]).output()
        .map_err(|e| anyhow!("diskutil eject {}: {}", d.disk, e))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        // "was already ejected" is ok
        if !msg.contains("not mounted") && !msg.contains("already") && !msg.contains("not currently mounted") {
            anyhow::bail!("{}", msg.trim());
        }
    }
    Ok(())
}

pub fn sync_dir(_p: &Path) {
    unsafe { libc::sync(); }
    // Also run sync command for macOS
    let _ = Command::new("sync").status();
}

pub fn reread(d: &Drive) -> anyhow::Result<PathBuf> {
    sync_dir(Path::new(&d.dev));
    if let Some(mnt) = mount_point(d) {
        let _ = Command::new("diskutil").args(["unmount", &mnt.to_string_lossy()]).output();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    // Give the calculator a moment to reset its FAT cache
    std::thread::sleep(std::time::Duration::from_millis(500));
    mount(d)
}
