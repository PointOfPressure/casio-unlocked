//! macOS CG100+ link: gint's fxlink bulk interface (07cf:6102, class ff / subclass 77) through rusb.
//! Same Pipe contract as Linux's usbfs.rs; no driver or root rights are needed on macOS.

use crate::link::Pipe;
use rusb::{Context, Device, DeviceHandle, Direction, TransferType, UsbContext};
use std::time::{Duration, Instant};

const VID: u16 = 0x07cf;
const PID: u16 = 0x6102;
const CLASS: u8 = 0xff;
const SUBCLASS: u8 = 0x77;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Found {
    bus: u8,
    addr: u8,
    ifno: u8,
    ep_in: u8,
    ep_out: u8,
}

fn find() -> Option<(Found, Device<Context>)> {
    let ctx = Context::new().ok()?;
    for device in ctx.devices().ok()?.iter() {
        let desc = device.device_descriptor().ok()?;
        if desc.vendor_id() != VID || desc.product_id() != PID {
            continue;
        }
        let cfg = device.active_config_descriptor().ok()?;
        for iface in cfg.interfaces() {
            for d in iface.descriptors() {
                if d.class_code() != CLASS || d.sub_class_code() != SUBCLASS {
                    continue;
                }
                let (mut ep_in, mut ep_out) = (0x81u8, 0x02u8);
                for ep in d.endpoint_descriptors() {
                    if ep.transfer_type() != TransferType::Bulk {
                        continue;
                    }
                    match ep.direction() {
                        Direction::In => ep_in = ep.address(),
                        Direction::Out => ep_out = ep.address(),
                    }
                }
                let at = Found {
                    bus: device.bus_number(),
                    addr: device.address(),
                    ifno: d.interface_number(),
                    ep_in,
                    ep_out,
                };
                return Some((at, device.clone()));
            }
        }
    }
    None
}

pub struct MacLink {
    at: Found,
    handle: Option<DeviceHandle<Context>>,
    t0: Instant,
}

impl MacLink {
    pub fn open() -> Result<Self, String> {
        let (at, device) = find().ok_or("no CG100+ add-in link on USB (open CG100+ with the cable in)")?;
        let handle = device.open().map_err(|e| format!("open link: {e}"))?;
        handle.claim_interface(at.ifno).map_err(|e| format!("claim link interface: {e}"))?;
        crate::log::line(&format!("link: opened 07cf:{PID:04x} interface {} (in {:02x}, out {:02x})", at.ifno, at.ep_in, at.ep_out));
        Ok(MacLink { at, handle: Some(handle), t0: Instant::now() })
    }

    fn handle(&self) -> Result<&DeviceHandle<Context>, String> {
        self.handle.as_ref().ok_or_else(|| "link is closed".into())
    }
}

impl Pipe for MacLink {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        let n = self.handle()?.write_bulk(self.at.ep_out, data, Duration::from_secs(2)).map_err(|e| format!("send: {e}"))?;
        if n == data.len() { Ok(()) } else { Err(format!("sent {n} of {} bytes", data.len())) }
    }

    fn recv(&mut self, ms: u32) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; 16384];
        match self.handle()?.read_bulk(self.at.ep_in, &mut b, Duration::from_millis(ms as u64)) {
            Ok(n) => {
                b.truncate(n);
                Ok(b)
            }
            Err(rusb::Error::Timeout) => Ok(vec![]),
            Err(e) => Err(format!("receive: {e}")),
        }
    }

    fn close(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.release_interface(self.at.ifno);
        }
    }

    fn still_there(&mut self) -> bool {
        find().is_some_and(|(at, _)| at.bus == self.at.bus && at.addr == self.at.addr)
    }

    fn reopen(&mut self) -> Result<bool, String> {
        let Some((at, device)) = find() else { return Ok(false) };
        self.close();
        let handle = device.open().map_err(|e| format!("reopen link: {e}"))?;
        handle.claim_interface(at.ifno).map_err(|e| format!("claim link interface: {e}"))?;
        self.at = at;
        self.handle = Some(handle);
        Ok(true)
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn elapsed(&self) -> Duration {
        self.t0.elapsed()
    }
}

impl Drop for MacLink {
    fn drop(&mut self) {
        self.close();
    }
}
