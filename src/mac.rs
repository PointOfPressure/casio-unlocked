//! macOS USB transport: detect Casio devices via ioreg/system_profiler and
//! provide a transport for the OS Update protocol (C0/C1/C2) via rusb.

use crate::proto::{Fail, R, Transport, CHUNK};
use std::process::Command;
use std::time::{Duration, Instant};
use std::thread::sleep;

/// Parse ioreg -p IOUSB -l -w 0 for idVendor 07cf and idProduct.
pub fn casio_products() -> Vec<String> {
    // Primary: system_profiler is most reliable on macOS
    if let Ok(out) = Command::new("system_profiler").args(["SPUSBDataType"]).output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut pids = Vec::new();
        let mut cur_product: Option<String> = None;
        let mut cur_vendor_is_casio = false;
        for line in txt.lines() {
            let lower = line.to_lowercase();
            let trimmed = lower.trim();
            let is_device_header = trimmed.ends_with(':') && line.starts_with("        ") && !line.starts_with("          ");
            if is_device_header {
                if cur_vendor_is_casio {
                    if let Some(pid) = cur_product.take() {
                        if pid.len() >= 4 && !pids.contains(&pid) { pids.push(pid); }
                    }
                }
                cur_product = None;
                cur_vendor_is_casio = lower.contains("casio");
            }
            if lower.contains("product id:") {
                if let Some(hex) = lower.split("0x").nth(1) {
                    let pid = hex.split_whitespace().next().unwrap_or("").trim_matches(|c: char| !c.is_ascii_hexdigit());
                    if pid.len() >= 4 {
                        cur_product = Some(pid[0..4].to_string());
                    }
                }
            }
            if lower.contains("vendor id: 0x07cf") {
                cur_vendor_is_casio = true;
            }
            if cur_product.is_some() && cur_vendor_is_casio {
                if let Some(pid) = cur_product.take() {
                    if !pids.contains(&pid) { pids.push(pid); }
                }
                cur_vendor_is_casio = false;
            }
        }
        if cur_vendor_is_casio {
            if let Some(pid) = cur_product {
                if !pids.contains(&pid) { pids.push(pid); }
            }
        }
        if !pids.is_empty() { return pids; }
    }
    // Fallback: ioreg -p IOUSB -l -w 0 with per-device block parsing
    if let Ok(out) = Command::new("ioreg").args(["-p", "IOUSB", "-l", "-w", "0"]).output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut pids = Vec::new();
        let mut cur_vendor: Option<String> = None;
        let mut cur_product: Option<String> = None;
        let mut cur_is_casio = false;
        for line in txt.lines() {
            let t = line.trim();
            if t.starts_with("+-o") {
                if let (Some(v), Some(p)) = (cur_vendor.take(), cur_product.take()) {
                    let vendor_is_casio = v == "1999" || v.to_lowercase() == "07cf" || v.parse::<u32>().map(|n| n == 0x07cf).unwrap_or(false);
                    if vendor_is_casio || cur_is_casio {
                        let pid = if let Ok(n) = p.parse::<u32>() { format!("{:04x}", n) } else { p.clone() };
                        pids.push(pid.to_lowercase());
                    }
                }
                cur_is_casio = t.to_lowercase().contains("casio");
                cur_vendor = None;
                cur_product = None;
            }
            if t.contains("\"idVendor\"") {
                if let Some(eq) = t.find('=') {
                    let v = t[eq+1..].trim().trim_matches('\"').split_whitespace().next().unwrap_or("").trim();
                    cur_vendor = Some(v.to_string());
                    if v == "1999" { cur_is_casio = true; }
                }
            } else if t.contains("\"idProduct\"") {
                if let Some(eq) = t.find('=') {
                    let v = t[eq+1..].trim().trim_matches('\"').split_whitespace().next().unwrap_or("").trim();
                    cur_product = Some(v.to_string());
                }
            }
            if cur_vendor.is_some() && cur_product.is_some() {
                let v = cur_vendor.clone().unwrap();
                let p = cur_product.clone().unwrap();
                let vendor_is_casio = v == "1999" || v.to_lowercase() == "07cf" || v.parse::<u32>().map(|n| n == 0x07cf).unwrap_or(false);
                if vendor_is_casio || cur_is_casio {
                    let pid = if let Ok(n) = p.parse::<u32>() { format!("{:04x}", n) } else { p.clone() };
                    pids.push(pid.to_lowercase());
                    cur_vendor = None;
                    cur_product = None;
                    cur_is_casio = false;
                }
            }
        }
        if let (Some(v), Some(p)) = (cur_vendor, cur_product) {
            let vendor_is_casio = v == "1999" || v.to_lowercase() == "07cf" || v.parse::<u32>().map(|n| n == 0x07cf).unwrap_or(false);
            if vendor_is_casio || cur_is_casio {
                let pid = if let Ok(n) = p.parse::<u32>() { format!("{:04x}", n) } else { p };
                pids.push(pid.to_lowercase());
            }
        }
        if !pids.is_empty() { return pids; }
    }
    if let Ok(out) = Command::new("diskutil").arg("list").output() {
        let txt = String::from_utf8_lossy(&out.stdout);
        for line in txt.lines() {
            let fat = line.contains("MS-DOS") || line.contains("FAT");
            let mb = line.split_whitespace().rev().find_map(|s| s.parse::<f64>().ok());
            if fat && mb.is_some_and(|n| (3.0..=16.0).contains(&n)) {
                return vec!["6103".to_string()];
            }
        }
    }
    vec![]
}

/// A stable-enough identity for the retry logic: the CASIO device's USB location and product ID.
/// `device::settle()` only needs to see the same calculator stay on USB; it never uses this to open it.
pub fn find_casio_bsd_node() -> Option<(String, String)> {
    let out = Command::new("system_profiler").args(["SPUSBDataType"]).output().ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut vendor = false;
    let mut pid: Option<String> = None;
    let mut location: Option<String> = None;
    for line in txt.lines() {
        let lower = line.trim().to_ascii_lowercase();
        // A shallower heading starts a new device block.
        let indent = line.len() - line.trim_start().len();
        if indent <= 6 && lower.ends_with(':') {
            vendor = false;
            pid = None;
            location = None;
        }
        if lower.contains("vendor id: 0x07cf") {
            vendor = true;
        }
        if lower.contains("product id: 0x") {
            if let Some(hex) = lower.split("0x").nth(1) {
                let p = hex.split_whitespace().next().unwrap_or("").trim_matches(|c: char| !c.is_ascii_hexdigit());
                if p.len() >= 4 {
                    pid = Some(p[..4].to_string());
                }
            }
        }
        if lower.contains("location id: 0x") {
            if let Some(hex) = lower.split("0x").nth(1) {
                let l = hex.split_whitespace().next().unwrap_or("").trim_matches(|c: char| !c.is_ascii_hexdigit());
                if !l.is_empty() {
                    location = Some(l.to_string());
                }
            }
        }
        if vendor {
            if let (Some(p), Some(l)) = (pid.as_ref(), location.as_ref()) {
                if p == "6101" || p == "6102" {
                    return Some((l.clone(), p.clone()));
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use rusb::{Context, DeviceHandle, Direction, TransferType, UsbContext};

    const VID: u16 = 0x07cf;
    const PID_6101: u16 = 0x6101;
    const PID_6102: u16 = 0x6102;

    fn update_identity() -> Option<(u8, u8)> {
        let Ok(ctx) = Context::new() else { return None };
        let Ok(devices) = ctx.devices() else { return None };
        devices.iter().find_map(|device| {
            device.device_descriptor().ok().and_then(|d| {
                (d.vendor_id() == VID && (d.product_id() == PID_6101 || d.product_id() == PID_6102))
                    .then_some((device.bus_number(), device.address()))
            })
        })
    }

    pub struct MacTransport {
        handle: Option<DeviceHandle<Context>>,
        ep_in: u8,
        ep_out: u8,
        tag: u32,
        bus: u8,
        addr: u8,
    }

    impl MacTransport {
        pub fn open() -> R<Self> {
            let pids = casio_products();
            if pids.is_empty() {
                return Err(Fail::Gone("no CASIO device (07cf) on USB".into()));
            }
            let pid_str = &pids[0];
            let pid = u16::from_str_radix(pid_str, 16).unwrap_or(0);
            if pid != PID_6101 && pid != PID_6102 {
                return Err(Fail::Refused(format!("calc is 07cf:{pid_str}, not in OS Update mode (07cf:6102)")));
            }
            // Try rusb
            let ctx = Context::new().map_err(|e| Fail::Gone(format!("rusb context: {e}")))?;
            let mut handle: Option<DeviceHandle<Context>> = None;
            let mut ep_in = 0x81;
            let mut ep_out = 0x02;
            let mut bus = 0;
            let mut addr = 0;
            for device in ctx.devices().map_err(|e| Fail::Gone(format!("rusb devices: {e}")))?.iter() {
                let desc = device.device_descriptor().map_err(|e| Fail::Gone(format!("desc: {e}")))?;
                if desc.vendor_id() != VID { continue; }
                let p = desc.product_id();
                if p != PID_6101 && p != PID_6102 { continue; }
                let h = device.open().map_err(|e| Fail::Gone(format!("open: {e}")))?;
                // Detach kernel driver if needed (mass storage)
                let _ = h.detach_kernel_driver(0);
                // Find endpoints
                if let Ok(cfg) = device.active_config_descriptor() {
                    for iface in cfg.interfaces() {
                        for d in iface.descriptors() {
                            for ep in d.endpoint_descriptors() {
                                if ep.transfer_type() == TransferType::Bulk {
                                    match ep.direction() {
                                        Direction::In => ep_in = ep.address(),
                                        Direction::Out => ep_out = ep.address(),
                                    }
                                }
                            }
                        }
                    }
                }
                h.claim_interface(0).map_err(|e| Fail::Gone(format!("claim: {e}")))?;
                handle = Some(h);
                bus = device.bus_number();
                addr = device.address();
                break;
            }
            let handle = handle.ok_or_else(|| Fail::Gone("found 07cf:6102 via ioreg but could not open via rusb; is another driver holding it? try sudo".into()))?;
            Ok(MacTransport { handle: Some(handle), ep_in, ep_out, tag: 1, bus, addr })
        }

        fn bot(&mut self, cdb: &[u8; 16], dir: u8, data_len: u32, data: &mut [u8]) -> R<()> {
            let handle = self.handle.as_mut().ok_or_else(|| Fail::Gone("device closed".into()))?;
            // CBW: 31 bytes
            let mut cbw = [0u8; 31];
            cbw[0..4].copy_from_slice(&0x43425355u32.to_le_bytes()); // dCBWSignature
            cbw[4..8].copy_from_slice(&self.tag.to_le_bytes());
            cbw[8..12].copy_from_slice(&data_len.to_le_bytes());
            cbw[12] = dir; // bmCBWFlags: 0x80 IN, 0x00 OUT
            cbw[13] = 0; // bCBWLUN
            cbw[14] = 16; // bCBWCBLength
            cbw[15..31].copy_from_slice(cdb);
            self.tag = self.tag.wrapping_add(1);
            handle.write_bulk(self.ep_out, &cbw, Duration::from_secs(5)).map_err(|e| Fail::Gone(format!("CBW: {e}")))?;
            if data_len > 0 {
                if dir == 0x80 {
                    let n = handle.read_bulk(self.ep_in, data, Duration::from_secs(5)).map_err(|e| Fail::Gone(format!("DATA IN: {e}")))?;
                    if n != data_len as usize {
                        return Err(Fail::Gone(format!("short read {n} != {data_len}")));
                    }
                } else {
                    handle.write_bulk(self.ep_out, &data[..data_len as usize], Duration::from_secs(5)).map_err(|e| Fail::Gone(format!("DATA OUT: {e}")))?;
                }
            }
            // CSW: 13 bytes
            let mut csw = [0u8; 13];
            let n = handle.read_bulk(self.ep_in, &mut csw, Duration::from_secs(5)).map_err(|e| Fail::Gone(format!("CSW: {e}")))?;
            if n != 13 || &csw[0..4] != b"USBS" {
                return Err(Fail::Gone(format!("bad CSW {n}")));
            }
            if csw[12] != 0 {
                return Err(Fail::Proto(format!("SCSI failed status {}", csw[12])));
            }
            Ok(())
        }

        fn scsi(&mut self, cdb: &[u8; 16], dir: u8, buf: &mut [u8]) -> R<()> {
            self.bot(cdb, dir, buf.len() as u32, buf)
        }

        fn status(&mut self) -> R<(u32, u32)> {
            let mut buf = [0u8; 16];
            let mut cdb = [0u8; 16];
            cdb[0] = 0xC0;
            self.scsi(&cdb, 0x80, &mut buf)?;
            Ok((u32::from_be_bytes(buf[4..8].try_into().unwrap()), u32::from_be_bytes(buf[8..12].try_into().unwrap())))
        }

        fn cdb(op: u8, n: usize) -> [u8; 16] {
            let mut c = [0u8; 16];
            c[0] = op;
            c[4..8].copy_from_slice(&(n as u32).to_be_bytes());
            c
        }
    }

    impl Transport for MacTransport {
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
                self.scsi(&Self::cdb(0xC2, n), 0x00, &mut buf)?;
                pos += n;
                sleep(Duration::from_millis(5));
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
                        return Err(Fail::Proto(format!("timeout: wanted {n} bytes, got {} ({:?})", out.len(), crate::proto::show(&out[..out.len().min(16)]))));
                    }
                    sleep(Duration::from_millis(20));
                    continue;
                }
                let m = want.min(avail);
                let mut buf = vec![0u8; m];
                self.scsi(&Self::cdb(0xC1, m), 0x80, &mut buf)?;
                out.extend(buf);
                sleep(Duration::from_millis(1));
            }
            Ok(out)
        }
        fn reconnect(&mut self) -> R<()> {
            if let Some(h) = self.handle.take() {
                let _ = h.release_interface(0);
            }
            let t0 = Instant::now();
            loop {
                // Like the Linux transport, use the USB bus address, not the product ID:
                // a reboot keeps 07cf:6101/6102 but gets a new device address.
                if let Some((bus, addr)) = update_identity()
                    && (bus != self.bus || addr != self.addr)
                {
                    break;
                }
                if t0.elapsed() > Duration::from_secs(120) {
                    return Err(Fail::Gone("calc did not come back on USB within 120 s".into()));
                }
                sleep(Duration::from_millis(50));
            }
            sleep(Duration::from_secs(1));
            let new = MacTransport::open()?;
            *self = new;
            Ok(())
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;
    pub struct MacTransport { path: String, devnum: String }
    impl MacTransport {
        pub fn open() -> R<Self> { Err(Fail::Gone("not macOS".into())) }
    }
    impl Transport for MacTransport {
        fn write(&mut self, _data: &[u8]) -> R<()> { Err(Fail::Gone("not macOS".into())) }
        fn read(&mut self, _n: usize, _timeout: Duration) -> R<Vec<u8>> { Err(Fail::Gone("not macOS".into())) }
        fn reconnect(&mut self) -> R<()> { Err(Fail::Gone("not macOS".into())) }
    }
}

pub use imp::MacTransport;
