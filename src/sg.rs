//! Linux transport: CASIO's vendor SCSI commands C0/C1/C2 over SG_IO on /dev/sgN.
//! Same timing as cg100_restore.py's SgTransport.

use crate::proto::{BACK_WITHIN, CHUNK, Fail, R, Transport};
use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[repr(C)]
struct SgIoHdr {
    interface_id: i32,
    dxfer_direction: i32,
    cmd_len: u8,
    mx_sb_len: u8,
    iovec_count: u16,
    dxfer_len: u32,
    dxferp: *mut libc::c_void,
    cmdp: *const u8,
    sbp: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    usr_ptr: *mut libc::c_void,
    status: u8,
    masked_status: u8,
    msg_status: u8,
    sb_len_wr: u8,
    host_status: u16,
    driver_status: u16,
    resid: i32,
    duration: u32,
    info: u32,
}

const SG_IO: libc::c_ulong = 0x2285;
const SG_TO_DEV: i32 = -2;
const SG_FROM_DEV: i32 = -3;

fn rd(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string())
}

/// The USB device directory above a sysfs node, if any.
fn usb_parent(mut d: PathBuf) -> Option<PathBuf> {
    while d.as_os_str().len() > 1 {
        if d.join("idVendor").exists() {
            return Some(d);
        }
        d = d.parent()?.to_path_buf();
    }
    None
}

/// Product IDs of every CASIO (07cf) USB device present. Needs no privileges.
pub fn casio_products() -> Vec<String> {
    let mut out = vec![];
    if let Ok(rdir) = fs::read_dir("/sys/bus/usb/devices") {
        for e in rdir.flatten() {
            let p = e.path();
            if rd(&p, "idVendor").as_deref() == Some("07cf")
                && let Some(pid) = rd(&p, "idProduct")
            {
                out.push(pid);
            }
        }
    }
    out
}

/// -> (/dev/sgN, product id, usb devnum) of the first CASIO mass-storage device.
pub fn find_calc() -> Option<(String, String, String)> {
    let mut sgs: Vec<_> = fs::read_dir("/sys/class/scsi_generic").ok()?.flatten().map(|e| e.path()).collect();
    sgs.sort();
    for p in sgs {
        let Ok(dev) = fs::canonicalize(p.join("device")) else { continue };
        if let Some(u) = usb_parent(dev)
            && rd(&u, "idVendor").as_deref() == Some("07cf")
        {
            let name = p.file_name()?.to_string_lossy().into_owned();
            return Some((format!("/dev/{name}"), rd(&u, "idProduct")?, rd(&u, "devnum")?));
        }
    }
    None
}

pub fn is_update_mode(pid: &str) -> bool {
    pid == "6101" || pid == "6102"
}

pub struct SgTransport {
    pub path: String,
    devnum: String,
    file: Option<fs::File>,
    next_ok: Instant,
    back_within: Duration,
}

fn open_rw(path: &str) -> R<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| Fail::Gone(format!("can't open {path}: {e}")))
}

impl SgTransport {
    pub fn open() -> R<Self> {
        let mut found = find_calc();
        if found.is_none() && !casio_products().is_empty() {
            // The calc is on USB but the sg driver isn't loaded.
            let _ = std::process::Command::new("modprobe").arg("sg").status();
            let t0 = Instant::now();
            while found.is_none() && t0.elapsed() < Duration::from_secs(5) {
                sleep(Duration::from_millis(200));
                found = find_calc();
            }
        }
        let (path, pid, devnum) = found.ok_or_else(|| Fail::Gone("no CASIO device (07cf) on USB".into()))?;
        if !is_update_mode(&pid) {
            return Err(Fail::Refused(format!("calc is 07cf:{pid}, not in OS Update mode (07cf:6102)")));
        }
        crate::log::line(&format!("opening {path} (07cf:{pid}, dev {devnum})"));
        let file = open_rw(&path)?;
        Ok(SgTransport { path, devnum, file: Some(file), next_ok: Instant::now(), back_within: BACK_WITHIN })
    }

    fn scsi(&mut self, cdb: &[u8; 16], dir: i32, buf: &mut [u8]) -> R<()> {
        let now = Instant::now();
        if now < self.next_ok {
            sleep(self.next_ok - now);
        }
        let mut sense = [0u8; 32];
        let mut h = SgIoHdr {
            interface_id: b'S' as i32,
            dxfer_direction: dir,
            cmd_len: 16,
            mx_sb_len: 32,
            iovec_count: 0,
            dxfer_len: buf.len() as u32,
            dxferp: buf.as_mut_ptr().cast(),
            cmdp: cdb.as_ptr(),
            sbp: sense.as_mut_ptr(),
            timeout: 5000,
            flags: 0,
            pack_id: 0,
            usr_ptr: std::ptr::null_mut(),
            status: 0,
            masked_status: 0,
            msg_status: 0,
            sb_len_wr: 0,
            host_status: 0,
            driver_status: 0,
            resid: 0,
            duration: 0,
            info: 0,
        };
        let fd = self.file.as_ref().map(|f| f.as_raw_fd()).ok_or_else(|| Fail::Gone("device closed".into()))?;
        let r = unsafe { libc::ioctl(fd, SG_IO as _, &mut h as *mut SgIoHdr) };
        if r < 0 {
            return Err(Fail::Gone(format!("SCSI {:02X}: {}", cdb[0], std::io::Error::last_os_error())));
        }
        if h.host_status != 0 {
            return Err(Fail::Gone(format!("SCSI {:02X}: host status {:#x}", cdb[0], h.host_status)));
        }
        if h.status != 0 || h.driver_status != 0 {
            return Err(Fail::Proto(format!(
                "SCSI {:02X} failed: status {:#x} driver {:#x}",
                cdb[0], h.status, h.driver_status
            )));
        }
        Ok(())
    }

    fn status(&mut self) -> R<(u32, u32)> {
        let mut buf = [0u8; 16];
        let mut cdb = [0u8; 16];
        cdb[0] = 0xC0;
        self.scsi(&cdb, SG_FROM_DEV, &mut buf)?;
        Ok((
            u32::from_be_bytes(buf[4..8].try_into().unwrap()),
            u32::from_be_bytes(buf[8..12].try_into().unwrap()),
        ))
    }

    fn cdb(op: u8, n: usize) -> [u8; 16] {
        let mut c = [0u8; 16];
        c[0] = op;
        c[4..8].copy_from_slice(&(n as u32).to_be_bytes());
        c
    }
}

impl Transport for SgTransport {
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
            let mut buf = data[pos..pos + n].to_vec();
            self.scsi(&Self::cdb(0xC2, n), SG_TO_DEV, &mut buf)?;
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
                    return Err(Fail::Proto(format!(
                        "timeout: wanted {n} bytes, got {} ({:?})",
                        out.len(),
                        crate::proto::show(&out[..out.len().min(16)])
                    )));
                }
                sleep(Duration::from_millis(20));
                continue;
            }
            let m = want.min(avail);
            let mut buf = vec![0u8; m];
            self.scsi(&Self::cdb(0xC1, m), SG_FROM_DEV, &mut buf)?;
            self.next_ok = Instant::now() + Duration::from_millis(1);
            out.extend(buf);
        }
        Ok(out)
    }

    fn set_back_within(&mut self, d: Duration) {
        self.back_within = d;
    }

    fn write_blind(&mut self, data: &[u8]) -> R<()> {
        let mut buf = data.to_vec();
        self.scsi(&Self::cdb(0xC2, data.len()), SG_TO_DEV, &mut buf)
    }

    fn reconnect(&mut self) -> R<()> {
        self.file = None; // close first, like the original
        let t0 = Instant::now();
        loop {
            if let Some((_, _, devnum)) = find_calc()
                && devnum != self.devnum
            {
                break;
            }
            if t0.elapsed() > self.back_within {
                return Err(Fail::Gone(format!("calc did not come back on USB within {} s", self.back_within.as_secs())));
            }
            sleep(Duration::from_millis(50));
        }
        crate::log::line(&format!("reconnect: back after {} ms", t0.elapsed().as_millis()));
        sleep(Duration::from_secs(1));
        let (path, _pid, devnum) = find_calc().ok_or_else(|| Fail::Gone("calc vanished after reconnect".into()))?;
        self.file = Some(open_rw(&path)?);
        self.path = path;
        self.devnum = devnum;
        Ok(())
    }
}
