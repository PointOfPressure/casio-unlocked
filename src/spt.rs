//! Windows transport: CASIO's vendor SCSI commands C0/C1/C2 through IOCTL_SCSI_PASS_THROUGH_DIRECT
//! on the calc's USBSTOR device. No driver install; needs the admin rights the manifest asks for.

use crate::proto::{BACK_WITHIN, CHUNK, Fail, R, Transport};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::Storage::IscsiDisc::{IOCTL_SCSI_PASS_THROUGH_DIRECT, SCSI_PASS_THROUGH_DIRECT};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{GUID_DEVINTERFACE_CDROM, GUID_DEVINTERFACE_DISK};
use windows_sys::core::GUID;

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(crate) fn device_id(devinst: u32) -> Option<String> {
    let mut buf = [0u16; 512];
    let r = unsafe { CM_Get_Device_IDW(devinst, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if r != CR_SUCCESS {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]).to_ascii_uppercase())
}

/// The CASIO USB device ID above a devnode, e.g. "USB\VID_07CF&PID_6102\5&2B...". Walks up to 5 parents.
pub(crate) fn casio_ancestor(mut devinst: u32) -> Option<(u32, String)> {
    for _ in 0..6 {
        if let Some(id) = device_id(devinst)
            && id.starts_with("USB\\VID_07CF&PID_")
        {
            return Some((devinst, id));
        }
        let mut parent = 0u32;
        if unsafe { CM_Get_Parent(&mut parent, devinst, 0) } != CR_SUCCESS {
            return None;
        }
        devinst = parent;
    }
    None
}

fn pid_of(id: &str) -> String {
    id.split("PID_").nth(1).map(|s| s.chars().take(4).collect()).unwrap_or_default()
}

/// Product IDs of every CASIO (07cf) USB device present.
pub fn casio_products() -> Vec<String> {
    let mut out = vec![];
    unsafe {
        let usb = wide("USB");
        let set = SetupDiGetClassDevsW(std::ptr::null(), usb.as_ptr(), std::ptr::null_mut(), DIGCF_ALLCLASSES | DIGCF_PRESENT);
        if set == INVALID_HANDLE_VALUE as HDEVINFO || set == 0 {
            return out;
        }
        let mut i = 0;
        loop {
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut info) == 0 {
                break;
            }
            if let Some(id) = device_id(info.DevInst)
                && id.starts_with("USB\\VID_07CF&PID_")
            {
                out.push(pid_of(&id));
            }
            i += 1;
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// An add-in built on the CG100+ base has its USB link open: gint's device descriptor says 07cf:6102 like
/// OS Update mode, but with revision 0177 (CASIO's is 0100), so the hardware ID ends in REV_0177.
/// Windows has no driver for that vendor interface, so this only tells the window what it's looking at.
pub fn link_present() -> bool {
    let mut found = false;
    unsafe {
        let usb = wide("USB");
        let set = SetupDiGetClassDevsW(std::ptr::null(), usb.as_ptr(), std::ptr::null_mut(), DIGCF_ALLCLASSES | DIGCF_PRESENT);
        if set == INVALID_HANDLE_VALUE as HDEVINFO || set == 0 {
            return false;
        }
        let mut i = 0;
        loop {
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut info) == 0 {
                break;
            }
            if device_id(info.DevInst).is_some_and(|id| id.starts_with("USB\\VID_07CF&PID_")) {
                let mut buf = [0u16; 1024];
                let mut len = (buf.len() * 2) as u32;
                let r = CM_Get_DevNode_Registry_PropertyW(info.DevInst, CM_DRP_HARDWAREID, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len, 0);
                if r == CR_SUCCESS && String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]).to_ascii_uppercase().contains("REV_0177") {
                    found = true;
                    break;
                }
            }
            i += 1;
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    found
}

pub(crate) struct Iface {
    pub path: Vec<u16>,
    pub devinst: u32,
}

/// Present device interfaces of one class (disk, cdrom), with their devnodes.
pub(crate) fn interfaces(guid: &GUID) -> Vec<Iface> {
    let mut out = vec![];
    unsafe {
        let set = SetupDiGetClassDevsW(guid, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == INVALID_HANDLE_VALUE as HDEVINFO || set == 0 {
            return out;
        }
        let mut i = 0;
        loop {
            let mut ifd: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            ifd.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), guid, i, &mut ifd) == 0 {
                break;
            }
            i += 1;
            let mut need = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &ifd, std::ptr::null_mut(), 0, &mut need, std::ptr::null_mut());
            if need == 0 {
                continue;
            }
            // u64 storage keeps the detail struct aligned.
            let mut buf = vec![0u64; (need as usize).div_ceil(8) + 1];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &ifd, detail, need, std::ptr::null_mut(), &mut info) == 0 {
                continue;
            }
            let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let mut path = std::slice::from_raw_parts(p, n).to_vec();
            path.push(0);
            out.push(Iface { path, devinst: info.DevInst });
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// -> (interface path, CASIO USB device ID) of the calc's storage device in OS Update mode.
pub fn find_calc() -> Option<(Vec<u16>, String)> {
    for g in [&GUID_DEVINTERFACE_DISK, &GUID_DEVINTERFACE_CDROM] {
        for i in interfaces(g) {
            if let Some((_, id)) = casio_ancestor(i.devinst) {
                return Some((i.path, id));
            }
        }
    }
    None
}

#[repr(C, align(4096))]
struct Aligned([u8; CHUNK]);

#[repr(C)]
struct SptdSense {
    sptd: SCSI_PASS_THROUGH_DIRECT,
    filler: u32,
    sense: [u8; 32],
}

const DATA_OUT: u8 = 0;
const DATA_IN: u8 = 1;

pub struct SptTransport {
    h: HANDLE,
    usb_id: String,
    buf: Box<Aligned>,
    next_ok: Instant,
    back_within: Duration,
    /// How often a read asks the calc (C0) whether its reply is ready. The bootcode gets the official
    /// app's 400 ms: polling it every 20 ms is the one thing we did differently when a Windows PC got
    /// error 31 mid-upload twice in a row (1 Dec). The flasher, after the reconnect, keeps 20 ms:
    /// at 400 ms the 2880-packet OS write would take ~20 minutes instead of ~3.
    poll: Duration,
}

/// Bootcode stages (handshake, flasher upload): the official app's read poll.
const POLL_BOOT: Duration = Duration::from_millis(400);
/// After the reconnect the flasher is answering; this pace wrote every OS so far.
const POLL_FLASHER: Duration = Duration::from_millis(20);

unsafe impl Send for SptTransport {}

fn open_path(path: &[u16]) -> R<HANDLE> {
    let h = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        let e = unsafe { GetLastError() };
        return Err(Fail::Gone(format!("can't open the calculator (Windows error {e}; run as administrator)")));
    }
    Ok(h)
}

impl SptTransport {
    pub fn open() -> R<Self> {
        let pids = casio_products();
        if pids.is_empty() {
            return Err(Fail::Gone("no CASIO device (07cf) on USB".into()));
        }
        if !pids.iter().any(|p| p == "6101" || p == "6102") {
            return Err(Fail::Refused(format!("calc is 07cf:{}, not in OS Update mode (07cf:6102)", pids[0])));
        }
        let (path, usb_id) = find_calc().ok_or_else(|| {
            Fail::Gone("the calculator is on USB but Windows shows no storage device for it".into())
        })?;
        crate::log::line(&format!("opening {} ({usb_id}), products {pids:?}", String::from_utf16_lossy(&path).trim_end_matches('\0')));
        let h = open_path(&path)?;
        Ok(SptTransport { h, usb_id, buf: Box::new(Aligned([0; CHUNK])), next_ok: Instant::now(), back_within: BACK_WITHIN, poll: POLL_BOOT })
    }

    /// One pass-through command, tried up to 3 more times if Windows fails the call itself (error 31 and
    /// friends: the USB transfer broke, not the calc saying no), 400 ms apart. Illusionary's first clean
    /// Windows flash (0.5.0) had 7 single drops, each saved by one retry; two in a row would have cut the
    /// write. If a write had in fact got through, the calc sees a bad packet and says so; that stops the
    /// job, which it would have anyway.
    fn scsi(&mut self, cdb: [u8; 16], data_in: bool, n: usize) -> R<()> {
        const RETRIES: u32 = 3;
        let first = match self.scsi_once(cdb, data_in, n) {
            Err(Fail::Gone(first)) if self.h != INVALID_HANDLE_VALUE => first,
            r => return r,
        };
        let mut r = Err(Fail::Gone(first.clone()));
        for k in 1..=RETRIES {
            sleep(Duration::from_millis(400));
            crate::log::line(&format!("SCSI {:02X} len {n}: retry {k}/{RETRIES}", cdb[0]));
            r = self.scsi_once(cdb, data_in, n);
            match &r {
                Ok(()) => {
                    crate::log::line(&format!("SCSI {:02X} len {n}: retry {k} worked", cdb[0]));
                    return r;
                }
                Err(Fail::Gone(_)) if self.h != INVALID_HANDLE_VALUE && k < RETRIES => {}
                Err(e) => {
                    crate::log::line(&format!("SCSI {:02X} len {n}: retry {k} failed ({e}); giving up, first: {first}", cdb[0]));
                    return r;
                }
            }
        }
        r
    }

    fn scsi_once(&mut self, cdb: [u8; 16], data_in: bool, n: usize) -> R<()> {
        let now = Instant::now();
        if now < self.next_ok {
            sleep(self.next_ok - now);
        }
        let mut s: SptdSense = unsafe { std::mem::zeroed() };
        s.sptd.Length = std::mem::size_of::<SCSI_PASS_THROUGH_DIRECT>() as u16;
        s.sptd.CdbLength = 16;
        s.sptd.SenseInfoLength = 32;
        s.sptd.DataIn = if data_in { DATA_IN } else { DATA_OUT };
        s.sptd.DataTransferLength = n as u32;
        s.sptd.TimeOutValue = 5;
        s.sptd.DataBuffer = self.buf.0.as_mut_ptr().cast();
        s.sptd.SenseInfoOffset = std::mem::offset_of!(SptdSense, sense) as u32;
        s.sptd.Cdb = cdb;
        let mut ret = 0u32;
        let size = std::mem::size_of::<SptdSense>() as u32;
        let p = &mut s as *mut SptdSense as *mut core::ffi::c_void;
        let ok = unsafe { DeviceIoControl(self.h, IOCTL_SCSI_PASS_THROUGH_DIRECT, p, size, p, size, &mut ret, std::ptr::null_mut()) };
        if ok == 0 {
            let e = unsafe { GetLastError() };
            crate::log::line(&format!("SCSI {:02X} len {n}: DeviceIoControl failed, Windows error {e}", cdb[0]));
            return Err(Fail::Gone(format!("SCSI {:02X}: Windows error {e}", cdb[0])));
        }
        if s.sptd.ScsiStatus != 0 {
            crate::log::line(&format!(
                "SCSI {:02X} len {n}: status {:#x}, sense {:02x?}",
                cdb[0], s.sptd.ScsiStatus, &s.sense[..18]
            ));
            return Err(Fail::Proto(format!(
                "SCSI {:02X} failed: status {:#x} sense {:02x}/{:02x}",
                cdb[0], s.sptd.ScsiStatus, s.sense[2] & 0x0F, s.sense[12]
            )));
        }
        Ok(())
    }

    fn cdb(op: u8, n: usize) -> [u8; 16] {
        let mut c = [0u8; 16];
        c[0] = op;
        c[4..8].copy_from_slice(&(n as u32).to_be_bytes());
        c
    }

    fn status(&mut self) -> R<(u32, u32)> {
        self.scsi(Self::cdb(0xC0, 0), true, 16)?;
        let b = &self.buf.0;
        Ok((
            u32::from_be_bytes(b[4..8].try_into().unwrap()),
            u32::from_be_bytes(b[8..12].try_into().unwrap()),
        ))
    }

    fn close(&mut self) {
        if self.h != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.h) };
            self.h = INVALID_HANDLE_VALUE;
        }
    }
}

impl Drop for SptTransport {
    fn drop(&mut self) {
        self.close();
    }
}

impl Transport for SptTransport {
    fn write(&mut self, data: &[u8]) -> R<()> {
        let mut pos = 0;
        while pos < data.len() {
            let n = CHUNK.min(data.len() - pos);
            let t0 = Instant::now();
            while (self.status()?.1 as usize) < n {
                if t0.elapsed() > Duration::from_secs(10) {
                    return Err(Fail::Proto(format!("calc has no room for {n} bytes after 10 s")));
                }
                sleep(Duration::from_millis(20));
            }
            self.buf.0[..n].copy_from_slice(&data[pos..pos + n]);
            self.scsi(Self::cdb(0xC2, n), false, n)?;
            self.next_ok = Instant::now() + Duration::from_millis(5);
            pos += n;
        }
        Ok(())
    }

    fn read(&mut self, n: usize, timeout: Duration) -> R<Vec<u8>> {
        let mut out = Vec::with_capacity(n);
        let t0 = Instant::now();
        while out.len() < n {
            let want = CHUNK.min(n - out.len());
            let avail = self.status()?.0 as usize;
            if avail == 0 {
                if t0.elapsed() > timeout {
                    return Err(Fail::Proto(format!("timeout: wanted {n} bytes, got {}", out.len())));
                }
                sleep(self.poll);
                continue;
            }
            let m = want.min(avail);
            self.scsi(Self::cdb(0xC1, m), true, m)?;
            self.next_ok = Instant::now() + Duration::from_millis(1);
            out.extend_from_slice(&self.buf.0[..m]);
        }
        Ok(out)
    }

    fn flasher_is_up(&mut self) {
        self.poll = POLL_FLASHER;
    }

    fn set_back_within(&mut self, d: Duration) {
        self.back_within = d;
    }

    fn write_blind(&mut self, data: &[u8]) -> R<()> {
        if data.len() > CHUNK {
            return Err(Fail::Proto(format!("{} bytes don't fit one transfer", data.len())));
        }
        self.buf.0[..data.len()].copy_from_slice(data);
        self.scsi_once(Self::cdb(0xC2, data.len()), false, data.len())
    }

    /// The official app waits for "removed" then "arrived" (WM_DEVICECHANGE). Same here, by polling.
    fn reconnect(&mut self) -> R<()> {
        self.close();
        crate::log::line(&format!("reconnect: waiting for {} to leave", self.usb_id));
        let t0 = Instant::now();
        while find_calc().is_some_and(|(_, id)| id == self.usb_id) && t0.elapsed() < Duration::from_secs(10) {
            sleep(Duration::from_millis(50));
        }
        let t0 = Instant::now();
        let (path, id) = loop {
            if let Some(f) = find_calc() {
                break f;
            }
            if t0.elapsed() > self.back_within {
                return Err(Fail::Gone(format!("calc did not come back on USB within {} s", self.back_within.as_secs())));
            }
            sleep(Duration::from_millis(50));
        };
        crate::log::line(&format!("reconnect: back after {} ms as {id}", t0.elapsed().as_millis()));
        sleep(Duration::from_secs(1));
        self.h = open_path(&path)?;
        self.usb_id = id;
        self.poll = POLL_FLASHER;
        Ok(())
    }
}
