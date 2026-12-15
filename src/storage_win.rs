//! Windows side of storage.rs: find the calc's FAT volume, eject and remove it safely.

use super::{Drive, MAX, MIN};
use crate::spt::{casio_ancestor, interfaces, wide};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::*;

fn ioctl(h: HANDLE, code: u32, inp: &[u8], out: &mut [u8]) -> bool {
    let mut ret = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            code,
            if inp.is_empty() { std::ptr::null() } else { inp.as_ptr().cast() },
            inp.len() as u32,
            if out.is_empty() { std::ptr::null_mut() } else { out.as_mut_ptr().cast() },
            out.len() as u32,
            &mut ret,
            std::ptr::null_mut(),
        ) != 0
    }
}

fn open(path: &str, access: u32) -> Option<HANDLE> {
    let w = wide(path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    (h != INVALID_HANDLE_VALUE).then_some(h)
}

/// STORAGE_DEVICE_NUMBER.DeviceNumber of a volume or disk handle.
fn device_number(h: HANDLE) -> Option<u32> {
    let mut out = [0u8; 12];
    ioctl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut out).then(|| u32::from_le_bytes(out[4..8].try_into().unwrap()))
}

/// (disk number, disk devnode) for every disk whose USB device is a CASIO.
fn casio_disks() -> Vec<(u32, u32)> {
    let mut out = vec![];
    for i in interfaces(&GUID_DEVINTERFACE_DISK) {
        if casio_ancestor(i.devinst).is_none() {
            continue;
        }
        let h = unsafe {
            CreateFileW(i.path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
        };
        if h == INVALID_HANDLE_VALUE {
            continue;
        }
        if let Some(n) = device_number(h) {
            out.push((n, i.devinst));
        }
        unsafe { CloseHandle(h) };
    }
    out
}

fn volume_number(letter: char) -> Option<u32> {
    let h = open(&format!("\\\\.\\{letter}:"), 0)?;
    let n = device_number(h);
    unsafe { CloseHandle(h) };
    n
}

pub fn find() -> Option<Drive> {
    let casio = casio_disks();
    let mask = unsafe { GetLogicalDrives() };
    for b in 0..26u32 {
        if mask & (1 << b) == 0 {
            continue;
        }
        let letter = (b'A' + b as u8) as char;
        let root = wide(&format!("{letter}:\\"));
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 2 {
            continue; // DRIVE_REMOVABLE
        }
        let mut fs = [0u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32)
        };
        let fsname = String::from_utf16_lossy(&fs[..fs.iter().position(|&c| c == 0).unwrap_or(0)]);
        if ok == 0 || !fsname.starts_with("FAT") {
            continue;
        }
        let mut total = 0u64;
        if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) } == 0 {
            continue;
        }
        if !(MIN..=MAX).contains(&total) {
            continue;
        }
        // Prefer proof it is the calc; fall back to size + FAT if Windows hides the USB parent.
        let is_casio = match volume_number(letter) {
            Some(n) => casio.iter().any(|(d, _)| *d == n) || casio.is_empty(),
            None => casio.is_empty(),
        };
        if is_casio {
            let dev = format!("{letter}:");
            return Some(Drive { dev: dev.clone(), disk: dev, size: total });
        }
    }
    None
}

pub fn mount(d: &Drive) -> anyhow::Result<PathBuf> {
    Ok(PathBuf::from(format!("{}\\", d.dev)))
}

pub fn free(root: &Path) -> u64 {
    let w = wide(&root.to_string_lossy());
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
    avail
}

/// The volume's own size, which tells the storage layouts apart (layout::Layout::from_drive).
pub fn total(root: &Path) -> u64 {
    let w = wide(&root.to_string_lossy());
    let mut total = 0u64;
    unsafe { GetDiskFreeSpaceExW(w.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) };
    total
}

pub fn sync_dir(_root: &Path) {}

/// Flush, lock, dismount, eject, then ask Plug and Play to remove the device ("Safely Remove").
pub fn eject(d: &Drive) -> anyhow::Result<()> {
    let letter = d.dev.chars().next().unwrap_or('?');
    let number = volume_number(letter);
    let h = open(&format!("\\\\.\\{letter}:"), GENERIC_READ | GENERIC_WRITE)
        .ok_or_else(|| anyhow::anyhow!("can't open {letter}: (error {})", unsafe { GetLastError() }))?;
    unsafe { FlushFileBuffers(h) };
    let mut locked = false;
    for _ in 0..20 {
        if ioctl(h, FSCTL_LOCK_VOLUME, &[], &mut []) {
            locked = true;
            break;
        }
        sleep(Duration::from_millis(250));
    }
    if !locked {
        unsafe { CloseHandle(h) };
        anyhow::bail!("{letter}: is in use");
    }
    ioctl(h, FSCTL_DISMOUNT_VOLUME, &[], &mut []);
    ioctl(h, IOCTL_STORAGE_MEDIA_REMOVAL, &[0u8], &mut []); // PreventMediaRemoval = FALSE
    ioctl(h, IOCTL_STORAGE_EJECT_MEDIA, &[], &mut []);
    unsafe { CloseHandle(h) };

    let devnode = number.and_then(|n| casio_disks().into_iter().find(|(d, _)| *d == n).map(|(_, dn)| dn));
    let Some(devnode) = devnode else { return Ok(()) }; // volume already gone: ejected
    let target = casio_ancestor(devnode).map(|(dn, _)| dn).unwrap_or(devnode);
    for node in [devnode, target] {
        let mut veto: PNP_VETO_TYPE = 0;
        let mut name = [0u16; 260];
        let r = unsafe { CM_Request_Device_EjectW(node, &mut veto, name.as_mut_ptr(), name.len() as u32, 0) };
        if r == CR_SUCCESS && veto == 0 {
            return Ok(());
        }
    }
    anyhow::bail!("Windows refused to remove the device")
}
