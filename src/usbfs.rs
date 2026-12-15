//! Linux: the add-in link through usbfs (/dev/bus/usb/BBB/DDD), as pyusb does for cg100-remote.
//! Opening the node read-write needs root (or a udev rule), so the window runs this in the pkexec helper.

use crate::link::Pipe;
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

#[repr(C)]
struct BulkTransfer {
    ep: u32,
    len: u32,
    timeout: u32,
    data: *mut libc::c_void,
}

#[repr(C)]
struct UsbIoctl {
    ifno: libc::c_int,
    code: libc::c_int,
    data: *mut libc::c_void,
}

// <linux/usbdevice_fs.h>: _IOWR('U', 2, bulktransfer), _IOR('U', 15/16, unsigned int), _IOWR('U', 18, ioctl), _IO('U', 22)
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | (0x55 << 8) | nr
}
const BULK: u64 = ioc(3, 2, std::mem::size_of::<BulkTransfer>());
const CLAIM: u64 = ioc(2, 15, 4);
const RELEASE: u64 = ioc(2, 16, 4);
const IOCTL: u64 = ioc(3, 18, std::mem::size_of::<UsbIoctl>());
const DISCONNECT: u64 = ioc(0, 22, 0);

/// One add-in link on USB: where it is and its bulk endpoints.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub bus: u32,
    pub dev: u32,
    pub ifno: u32,
    pub ep_in: u8,
    pub ep_out: u8,
}

impl Found {
    pub fn node(&self) -> String {
        format!("/dev/bus/usb/{:03}/{:03}", self.bus, self.dev)
    }
}

fn rd(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string())
}

/// A CASIO (07cf) device with gint's vendor interface (class ff, subclass 77): an add-in built on the
/// CG100+ base is running with the cable in. In OS Update mode the same 07cf:6102 has a storage interface.
pub fn find() -> Option<Found> {
    let mut devs: Vec<_> = fs::read_dir("/sys/bus/usb/devices").ok()?.flatten().map(|e| e.path()).collect();
    devs.sort();
    for d in devs {
        if rd(&d, "idVendor").as_deref() != Some("07cf") {
            continue;
        }
        let (Some(bus), Some(dev)) = (rd(&d, "busnum").and_then(|s| s.parse().ok()), rd(&d, "devnum").and_then(|s| s.parse().ok())) else {
            continue;
        };
        let name = d.file_name()?.to_string_lossy().into_owned();
        let Ok(entries) = fs::read_dir(&d) else { continue };
        for i in entries.flatten().map(|e| e.path()) {
            if !i.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{name}:"))) {
                continue;
            }
            if rd(&i, "bInterfaceClass").as_deref() != Some("ff") || rd(&i, "bInterfaceSubClass").as_deref() != Some("77") {
                continue;
            }
            let ifno = rd(&i, "bInterfaceNumber").and_then(|s| u32::from_str_radix(&s, 16).ok()).unwrap_or(0);
            let (mut ep_in, mut ep_out) = (0x81u8, 0x02u8);
            for e in fs::read_dir(&i).into_iter().flatten().flatten().map(|e| e.path()) {
                if rd(&e, "type").as_deref() != Some("Bulk") {
                    continue;
                }
                let Some(a) = rd(&e, "bEndpointAddress").and_then(|s| u8::from_str_radix(&s, 16).ok()) else { continue };
                if a & 0x80 != 0 { ep_in = a } else { ep_out = a }
            }
            return Some(Found { bus, dev, ifno, ep_in, ep_out });
        }
    }
    None
}

/// True when the window can open the link itself (root, or the node is writable).
pub fn writable() -> bool {
    find().is_some_and(|f| {
        let c = std::ffi::CString::new(f.node()).unwrap();
        unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
    })
}

pub struct UsbLink {
    at: Found,
    file: Option<File>,
    t0: Instant,
}

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

impl UsbLink {
    pub fn open() -> Result<UsbLink, String> {
        let at = find().ok_or("no add-in link on USB")?;
        let mut l = UsbLink { at, file: None, t0: Instant::now() };
        l.claim()?;
        Ok(l)
    }

    fn claim(&mut self) -> Result<(), String> {
        let f = OpenOptions::new().read(true).write(true).open(self.at.node()).map_err(|e| format!("{}: {e}", self.at.node()))?;
        let mut ifno = self.at.ifno as libc::c_uint;
        let fd = f.as_raw_fd();
        if unsafe { libc::ioctl(fd, CLAIM as _, &mut ifno) } != 0 {
            // A kernel driver has it: let go of it (gint's vendor interface normally has none).
            let mut io = UsbIoctl { ifno: ifno as _, code: DISCONNECT as _, data: std::ptr::null_mut() };
            unsafe { libc::ioctl(fd, IOCTL as _, &mut io) };
            if unsafe { libc::ioctl(fd, CLAIM as _, &mut ifno) } != 0 {
                return Err(format!("can't claim the link: {}", errno()));
            }
        }
        crate::log::line(&format!("link: opened {} interface {} (in {:02x}, out {:02x})", self.at.node(), self.at.ifno, self.at.ep_in, self.at.ep_out));
        self.file = Some(f);
        Ok(())
    }

    fn bulk(&mut self, ep: u8, buf: &mut [u8], ms: u32) -> std::io::Result<usize> {
        let f = self.file.as_ref().ok_or_else(|| std::io::Error::from_raw_os_error(libc::ENODEV))?;
        let mut t = BulkTransfer { ep: ep as u32, len: buf.len() as u32, timeout: ms, data: buf.as_mut_ptr().cast() };
        let r = unsafe { libc::ioctl(f.as_raw_fd(), BULK as _, &mut t) };
        if r < 0 { Err(errno()) } else { Ok(r as usize) }
    }
}

impl Pipe for UsbLink {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        let mut d = data.to_vec();
        let ep = self.at.ep_out;
        match self.bulk(ep, &mut d, 2000) {
            Ok(n) if n == data.len() => Ok(()),
            Ok(n) => Err(format!("sent {n} of {} bytes", data.len())),
            Err(e) => Err(format!("send: {e}")),
        }
    }
    fn recv(&mut self, ms: u32) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; 16384];
        let ep = self.at.ep_in;
        match self.bulk(ep, &mut b, ms) {
            Ok(n) => {
                b.truncate(n);
                Ok(b)
            }
            Err(e) if e.raw_os_error() == Some(libc::ETIMEDOUT) => Ok(vec![]),
            Err(e) => Err(format!("receive: {e}")),
        }
    }
    fn close(&mut self) {
        if let Some(f) = self.file.take() {
            let mut ifno = self.at.ifno as libc::c_uint;
            unsafe { libc::ioctl(f.as_raw_fd(), RELEASE as _, &mut ifno) };
        }
    }
    fn still_there(&mut self) -> bool {
        find().is_some_and(|f| f.bus == self.at.bus && f.dev == self.at.dev)
    }
    fn reopen(&mut self) -> Result<bool, String> {
        let Some(at) = find() else { return Ok(false) };
        self.close();
        self.at = at;
        self.claim().map(|_| true)
    }
    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
    fn elapsed(&self) -> Duration {
        self.t0.elapsed()
    }
}

impl Drop for UsbLink {
    fn drop(&mut self) {
        self.close();
    }
}
