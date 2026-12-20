//! Bulk endpoints of the Droplet's vendor interface (class 0xFF), through nusb
//! (pure Rust: no libusb to ship). On Windows the firmware's MS OS 2.0
//! descriptors bind WinUSB to the interface, so no driver install is needed.
use std::time::Duration;

use nusb::descriptors::TransferType;
use nusb::transfer::{Bulk, Direction, In, Out};
use nusb::{Endpoint, MaybeFuture};

use crate::{DeviceError, Result, Transport};

const TIMEOUT: Duration = Duration::from_secs(5);
/// Large enough for a whole 64 kB READ response plus header and trailer.
const READ_LEN: usize = 66 * 1024;

pub struct UsbTransport {
    serial: Option<String>,
    ep_out: Endpoint<Bulk, Out>,
    ep_in: Endpoint<Bulk, In>,
}

fn usb<E: std::fmt::Display>(e: E) -> DeviceError {
    DeviceError::Usb(e.to_string())
}

impl UsbTransport {
    pub fn open(vid: u16, pid: u16) -> Result<Self> {
        let info = nusb::list_devices()
            .wait()
            .map_err(usb)?
            .find(|d| d.vendor_id() == vid && d.product_id() == pid)
            .ok_or(DeviceError::NotConnected)?;
        let serial = info.serial_number().map(str::to_string);
        let dev = info.open().wait().map_err(usb)?;
        let (num, ep_out, ep_in) = {
            let cfg = dev.active_configuration().map_err(usb)?;
            let alt = cfg
                .interface_alt_settings()
                .find(|a| a.class() == 0xFF)
                .ok_or_else(|| {
                    DeviceError::Usb("the Droplet has no vendor interface (old firmware?)".into())
                })?;
            let bulk = |dir: Direction| {
                alt.endpoints()
                    .find(|e| e.direction() == dir && e.transfer_type() == TransferType::Bulk)
                    .map(|e| e.address())
            };
            let out = bulk(Direction::Out)
                .ok_or_else(|| DeviceError::Usb("no bulk OUT endpoint".into()))?;
            let inp = bulk(Direction::In)
                .ok_or_else(|| DeviceError::Usb("no bulk IN endpoint".into()))?;
            (alt.interface_number(), out, inp)
        };
        let intf = dev.detach_and_claim_interface(num).wait().map_err(usb)?;
        Ok(UsbTransport {
            serial,
            ep_out: intf.endpoint::<Bulk, Out>(ep_out).map_err(usb)?,
            ep_in: intf.endpoint::<Bulk, In>(ep_in).map_err(usb)?,
        })
    }
}

/// Serial numbers of the Droplets on USB, without opening them (cheap enough
/// to poll). A Droplet without a serial string is listed as "".
pub fn present(vid: u16, pid: u16) -> Result<Vec<String>> {
    Ok(nusb::list_devices()
        .wait()
        .map_err(usb)?
        .filter(|d| d.vendor_id() == vid && d.product_id() == pid)
        .map(|d| d.serial_number().unwrap_or("").to_string())
        .collect())
}

impl Transport for UsbTransport {
    fn serial(&self) -> Option<String> {
        self.serial.clone()
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.ep_out.submit(data.to_vec().into());
        let c = self
            .ep_out
            .wait_next_complete(TIMEOUT)
            .ok_or(DeviceError::Timeout)?;
        c.status.map_err(usb)
    }

    fn read(&mut self) -> Result<Vec<u8>> {
        let mps = self.ep_in.max_packet_size().max(1);
        let len = READ_LEN.div_ceil(mps) * mps;
        let buf = self.ep_in.allocate(len);
        self.ep_in.submit(buf);
        match self.ep_in.wait_next_complete(TIMEOUT) {
            Some(c) => {
                c.status.map_err(usb)?;
                let mut v = c.buffer.into_vec();
                v.truncate(c.actual_len);
                Ok(v)
            }
            None => {
                self.ep_in.cancel_all();
                // reap the cancelled transfer so the next read starts clean
                let _ = self.ep_in.wait_next_complete(Duration::from_millis(200));
                Err(DeviceError::Timeout)
            }
        }
    }
}
