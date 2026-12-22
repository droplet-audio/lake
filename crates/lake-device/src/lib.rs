//! Talks to a Droplet over its USB vendor interface (the offload protocol of
//! droplet-device `firmware/droplet/include/offload_proto.h`; the reference host
//! is `firmware/host/droplet_sync.py`).
//!
//! One request (24 bytes) on bulk OUT, one response on bulk IN:
//! header `"DRS1" | u8 cmd | 0 | u16 seq | i32 status | u32 len`, `len` payload
//! bytes, trailer `u32 crc32 | i32 final_status | u32 valid_len`.
pub mod clips;
pub mod gestures;
#[cfg(not(target_os = "ios"))]
mod usb;

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::Serialize;

pub use clips::{split_channel, split_records, ChannelAudio, ClipAudio, ClipInfo, ClipMeta};
pub use gestures::{Colour, Effect, Gesture, Length, Light, MapError, Rule, When};
#[cfg(not(target_os = "ios"))]
pub use usb::UsbTransport;

pub const USB_VID: u16 = 0x1915; // Nordic (placeholder until a PID is assigned)
pub const USB_PID: u16 = 0x5244;

const REQ_MAGIC: u32 = 0x3151_5244; // "DRQ1"
const RSP_MAGIC: u32 = 0x3153_5244; // "DRS1"
const HDR: usize = 16;
const TRL: usize = 12;

const HELLO: u8 = 1;
const LIST: u8 = 2;
const READ: u8 = 3;
const DELETE: u8 = 4;
const SET_TIME: u8 = 5;
const GET_STATUS: u8 = 6;
const SET_PREROLL: u8 = 7;
const GET_GESTURES: u8 = 10;
const SET_GESTURES: u8 = 11;

const ENOTSUP: i32 = -95;
const EINVAL: i32 = -22;

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("no Droplet is connected")]
    NotConnected,
    #[error("USB: {0}")]
    Usb(String),
    #[error("the Droplet did not answer in time")]
    Timeout,
    #[error("garbled answer from the Droplet: {0}")]
    Protocol(String),
    #[error("this Droplet's firmware is too old for that; update it first")]
    Unsupported,
    #[error("the Droplet refused it (status {0})")]
    Refused(i32),
    #[error(transparent)]
    Map(#[from] MapError),
}

pub type Result<T> = std::result::Result<T, DeviceError>;

/// Moves bytes to and from the device. `read` returns whatever arrived next.
pub trait Transport: Send {
    fn write(&mut self, data: &[u8]) -> Result<()>;
    fn read(&mut self) -> Result<Vec<u8>>;
    /// The device's USB serial number: on a Droplet, the nRF5340's factory
    /// DEVICEID in hex, unique per chip and fixed for its life.
    fn serial(&self) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub cmd: u8,
    pub seq: u16,
    pub status: i32,
    pub payload: Vec<u8>,
}

pub fn build_request(cmd: u8, seq: u16, a: [u32; 4]) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[0..4].copy_from_slice(&REQ_MAGIC.to_le_bytes());
    b[4] = cmd;
    b[6..8].copy_from_slice(&seq.to_le_bytes());
    for (i, v) in a.iter().enumerate() {
        b[8 + 4 * i..12 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    b
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn i16_at(b: &[u8], i: usize) -> i16 {
    i16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn i32_at(b: &[u8], i: usize) -> i32 {
    i32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

/// One whole response at the start of `buf`: `Ok(Some((response, bytes used)))`,
/// `Ok(None)` while more bytes are needed.
pub fn parse_response(buf: &[u8]) -> Result<Option<(Response, usize)>> {
    if buf.len() < HDR {
        return Ok(None);
    }
    if u32_at(buf, 0) != RSP_MAGIC {
        return Err(DeviceError::Protocol("bad magic".into()));
    }
    let len = u32_at(buf, 12) as usize;
    if len > 32 << 20 {
        return Err(DeviceError::Protocol(format!("length {len}")));
    }
    let total = HDR + len + TRL;
    if buf.len() < total {
        return Ok(None);
    }
    let payload = &buf[HDR..HDR + len];
    let t = HDR + len;
    if crc32fast::hash(payload) != u32_at(buf, t) {
        return Err(DeviceError::Protocol("CRC mismatch".into()));
    }
    let fin = i32_at(buf, t + 4);
    let status = if fin != 0 { fin } else { i32_at(buf, 8) };
    Ok(Some((
        Response {
            cmd: buf[4],
            seq: u16_at(buf, 6),
            status,
            payload: payload.to_vec(),
        },
        total,
    )))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hello {
    pub protocol: u16,
    pub firmware: String,
    pub free_bytes: u64,
    pub clips: u32,
    pub time_valid: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DeviceStatus {
    pub recording: bool,
    pub error: bool,
    pub preroll_on: bool,
    pub usb_power: bool,
    pub charging: bool,
    pub battery_mv: Option<i16>,
    /// 1 red, 2 yellow, 3 green, None unknown.
    pub battery_color: Option<u8>,
    pub preroll_s: Option<u16>,
    pub preroll_min_s: Option<u16>,
    pub preroll_max_s: Option<u16>,
    pub led_pct: Option<u8>,
    /// Recording time left in the store, seconds.
    pub free_s: Option<u32>,
    /// The device clock is an estimate (not set by a host since its cold boot).
    pub time_approx: bool,
    /// The device clock now, Unix seconds.
    pub unix_now: u32,
    /// Cold boots counted by the device, and ms since this one (status v3):
    /// with a clip's stamp, when the clip started on the host's clock.
    pub boot_id: Option<u32>,
    pub boot_ms: Option<u64>,
}

/// The device's gesture map and the limits it reported.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GestureMap {
    /// Holding this long (x 0.1 s) switches the Droplet off. Mandatory.
    pub power_off_tenths: u8,
    pub rules: Vec<Rule>,
    pub max_rules: u8,
    pub max_clicks: u8,
    pub hold_min_tenths: u8,
    pub power_off_min_tenths: u8,
    pub power_off_max_tenths: u8,
    /// The red countdown starts this long before power-off; holds stay below it.
    pub countdown_tenths: u8,
}

pub struct Client<T: Transport> {
    t: T,
    seq: u16,
    buf: Vec<u8>,
}

impl<T: Transport> Client<T> {
    pub fn new(t: T) -> Self {
        Client {
            t,
            seq: 0,
            buf: Vec::new(),
        }
    }

    /// The unique serial of the connected Droplet, when the transport knows it.
    pub fn serial(&self) -> Option<String> {
        self.t.serial()
    }

    /// Sends one request and returns its response. Stale responses (an older
    /// sequence number, or the tail of one the host gave up on) are skipped.
    pub fn call(&mut self, cmd: u8, a: [u32; 4]) -> Result<Response> {
        self.seq = self.seq.wrapping_add(1);
        self.buf.clear();
        self.t.write(&build_request(cmd, self.seq, a))?;
        let magic = RSP_MAGIC.to_le_bytes();
        loop {
            match parse_response(&self.buf) {
                Ok(Some((r, used))) => {
                    self.buf.drain(..used);
                    if r.seq == self.seq && r.cmd == cmd {
                        return Ok(r);
                    }
                }
                Ok(None) => {
                    let more = self.t.read()?;
                    self.buf.extend_from_slice(&more);
                }
                Err(_) => {
                    // resynchronise on the next magic
                    match self.buf.windows(4).skip(1).position(|w| w == magic) {
                        Some(i) => {
                            self.buf.drain(..i + 1);
                        }
                        None => {
                            let keep = self.buf.len().saturating_sub(3);
                            self.buf.drain(..keep);
                        }
                    }
                }
            }
        }
    }

    fn ok(&mut self, cmd: u8, a: [u32; 4]) -> Result<Vec<u8>> {
        let r = self.call(cmd, a)?;
        match r.status {
            0 => Ok(r.payload),
            ENOTSUP => Err(DeviceError::Unsupported),
            s => Err(DeviceError::Refused(s)),
        }
    }

    pub fn hello(&mut self) -> Result<Hello> {
        let p = self.ok(HELLO, [0; 4])?;
        if p.len() < 42 {
            return Err(DeviceError::Protocol("short HELLO".into()));
        }
        let fw = &p[4..20];
        let end = fw.iter().position(|&c| c == 0).unwrap_or(fw.len());
        Ok(Hello {
            protocol: u16_at(&p, 0),
            firmware: String::from_utf8_lossy(&fw[..end]).into_owned(),
            free_bytes: u64::from_le_bytes(p[20..28].try_into().unwrap()),
            clips: u32_at(&p, 28),
            time_valid: p[40] != 0,
        })
    }

    pub fn status(&mut self) -> Result<DeviceStatus> {
        let p = self.ok(GET_STATUS, [0; 4])?;
        if p.len() < 32 {
            return Err(DeviceError::Protocol("short STATUS".into()));
        }
        let v2 = p.len() >= 48;
        let vbat = i16_at(&p, 4);
        Ok(DeviceStatus {
            recording: p[0] == 1,
            error: p[0] == 2,
            preroll_on: p[1] != 0,
            usb_power: p[2] != 0,
            charging: p[3] != 0,
            battery_mv: (vbat >= 0).then_some(vbat),
            battery_color: (v2 && p[37] != 0).then(|| p[37]),
            preroll_s: if p.len() >= 68 {
                Some(u16_at(&p, 64))
            } else {
                v2.then(|| p[32] as u16)
            },
            preroll_min_s: v2.then(|| p[33] as u16),
            preroll_max_s: if p.len() >= 68 {
                Some(u16_at(&p, 66))
            } else {
                v2.then(|| p[34] as u16)
            },
            led_pct: v2.then(|| p[35]),
            free_s: v2.then(|| u32_at(&p, 40)),
            time_approx: v2 && p[36] & 0x01 != 0,
            unix_now: u32_at(&p, 28),
            boot_id: (p.len() >= 64).then(|| u32_at(&p, 48)),
            boot_ms: (p.len() >= 64).then(|| u32_at(&p, 52) as u64 | (u32_at(&p, 56) as u64) << 32),
        })
    }

    /// The clips on the device, oldest first.
    pub fn clips(&mut self) -> Result<Vec<ClipInfo>> {
        let p = self.ok(LIST, [0; 4])?;
        clips::parse_list(&p).ok_or_else(|| DeviceError::Protocol("short LIST".into()))
    }

    /// A whole clip's stream, read in chunks (each CRC-checked); `progress`
    /// gets the bytes read so far. Fails rather than return a short clip.
    pub fn read_clip(&mut self, c: &ClipInfo, mut progress: impl FnMut(u32)) -> Result<Vec<u8>> {
        const CHUNK: u32 = 65536;
        let mut out = Vec::with_capacity(c.bytes as usize);
        while (out.len() as u32) < c.bytes {
            let want = CHUNK.min(c.bytes - out.len() as u32);
            let p = self.ok(READ, [c.id, c.start, out.len() as u32, want])?;
            if p.is_empty() {
                return Err(DeviceError::Protocol(format!(
                    "clip {}: no data at byte {}",
                    c.id,
                    out.len()
                )));
            }
            out.extend_from_slice(&p);
            progress(out.len() as u32);
        }
        out.truncate(c.bytes as usize);
        Ok(out)
    }

    /// The clip stamp at the head of a clip (boot id and boot clock: what
    /// tells two clips apart for good, since the device counts clip ids from
    /// what is stored and so uses them again after a sync). None for a clip
    /// without one (firmware before the stamp, or an empty clip).
    pub fn clip_stamp(&mut self, c: &ClipInfo) -> Result<Option<ClipMeta>> {
        let want = (clips::META_MAX as u32).min(c.bytes);
        if want == 0 {
            return Ok(None);
        }
        let p = self.ok(READ, [c.id, c.start, 0, want])?;
        Ok(clips::parse_meta(&p))
    }

    /// The device answers the address `(id, start)` with the low 31 bits of
    /// the start it stored; `start` in the list is that value.
    pub fn delete_clip(&mut self, c: &ClipInfo) -> Result<()> {
        self.ok(DELETE, [c.id, c.start, 0, 0]).map(|_| ())
    }

    /// Sets the device clock (Unix seconds). Clips recorded from now on carry
    /// exact start times; the device keeps the clock across power-off.
    pub fn set_time(&mut self, unix_s: u32) -> Result<()> {
        self.ok(SET_TIME, [unix_s, 0, 0, 0]).map(|_| ())
    }

    /// Sets the preroll length (stored on the device); the ring keeps the
    /// newest audio when it shrinks. Refused (-EINVAL) outside min..max.
    pub fn set_preroll_seconds(&mut self, seconds: u16) -> Result<()> {
        if seconds == 0 {
            return Err(DeviceError::Refused(EINVAL));
        }
        // a1 = 2: keep preroll on / off as it is
        self.ok(SET_PREROLL, [seconds as u32, 2, 0, 0]).map(|_| ())
    }

    pub fn gestures(&mut self) -> Result<GestureMap> {
        let p = self.ok(GET_GESTURES, [0; 4])?;
        if p.len() < 24 || p[0] != gestures::FORMAT {
            return Err(DeviceError::Unsupported);
        }
        let (power_off_tenths, rules) = gestures::decode(&p[8..24])?;
        Ok(GestureMap {
            power_off_tenths,
            rules,
            max_rules: p[1],
            max_clicks: p[2],
            hold_min_tenths: p[3],
            power_off_min_tenths: p[4],
            power_off_max_tenths: p[5],
            countdown_tenths: p[6],
        })
    }

    /// Validates, stores on the device (persisted) and reads the map back.
    pub fn set_gestures(&mut self, power_off_tenths: u8, rules: &[Rule]) -> Result<GestureMap> {
        let b = gestures::encode(power_off_tenths, rules)?;
        let mut a = [0u32; 4];
        for (i, v) in a.iter_mut().enumerate() {
            *v = u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap());
        }
        match self.call(SET_GESTURES, a)?.status {
            0 => {}
            ENOTSUP => return Err(DeviceError::Unsupported),
            EINVAL => {
                return Err(DeviceError::Protocol(
                    "the Droplet rejected the map as invalid".into(),
                ))
            }
            s => return Err(DeviceError::Refused(s)),
        }
        self.gestures()
    }
}

/// A child process speaking the protocol on stdin/stdout: the firmware's
/// `offload_sim` (host build of the real request handler), for tests.
pub struct PipeTransport {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl PipeTransport {
    pub fn spawn(cmd: &str, args: &[&str]) -> Result<Self> {
        let mut child = Command::new(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| DeviceError::Usb(e.to_string()))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Ok(PipeTransport {
            child,
            stdin,
            stdout,
        })
    }
}

impl Transport for PipeTransport {
    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.stdin
            .write_all(data)
            .and_then(|_| self.stdin.flush())
            .map_err(|e| DeviceError::Usb(e.to_string()))
    }
    fn read(&mut self) -> Result<Vec<u8>> {
        let mut b = vec![0u8; 65536];
        let n = self
            .stdout
            .read(&mut b)
            .map_err(|e| DeviceError::Usb(e.to_string()))?;
        if n == 0 {
            return Err(DeviceError::NotConnected);
        }
        b.truncate(n);
        Ok(b)
    }
}

impl Drop for PipeTransport {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Serial numbers of the Droplets on USB, without claiming them.
#[cfg(not(target_os = "ios"))]
pub fn present() -> Result<Vec<String>> {
    usb::present(USB_VID, USB_PID)
}

/// Opens the first Droplet on USB.
#[cfg(not(target_os = "ios"))]
pub fn connect() -> Result<Client<UsbTransport>> {
    Ok(Client::new(UsbTransport::open(USB_VID, USB_PID)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Answers from a script, in chunks of `chunk` bytes.
    struct Scripted {
        out: VecDeque<u8>,
        chunk: usize,
        sent: Vec<Vec<u8>>,
    }
    impl Transport for Scripted {
        fn write(&mut self, d: &[u8]) -> Result<()> {
            self.sent.push(d.to_vec());
            Ok(())
        }
        fn read(&mut self) -> Result<Vec<u8>> {
            if self.out.is_empty() {
                return Err(DeviceError::Timeout);
            }
            let n = self.chunk.min(self.out.len());
            Ok(self.out.drain(..n).collect())
        }
    }

    fn rsp(cmd: u8, seq: u16, status: i32, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&RSP_MAGIC.to_le_bytes());
        v.push(cmd);
        v.push(0);
        v.extend_from_slice(&seq.to_le_bytes());
        v.extend_from_slice(&status.to_le_bytes());
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v.extend_from_slice(payload);
        v.extend_from_slice(&crc32fast::hash(payload).to_le_bytes());
        v.extend_from_slice(&0i32.to_le_bytes());
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v
    }

    #[test]
    fn request_layout() {
        let b = build_request(SET_GESTURES, 0x1234, [0x0122_0801, 2, 3, 4]);
        assert_eq!(&b[0..4], b"DRQ1");
        assert_eq!(b[4], 11);
        assert_eq!(&b[6..8], &[0x34, 0x12]);
        assert_eq!(&b[8..12], &[0x01, 0x08, 0x22, 0x01]);
    }

    #[test]
    fn stale_and_garbage_skipped() {
        let mut payload = vec![3u8, 5, 8, 11, 30, 60, 15, 0x1F];
        payload.extend_from_slice(&[45, 0x01, 0x01, 0, 0x02, 0x03, 0x17]);
        payload.resize(24, 0);
        let mut out = b"junk".to_vec();
        out.extend(rsp(GET_GESTURES, 9, 0, &[0; 24])); // an old answer
        out.extend(rsp(GET_GESTURES, 1, 0, &payload));
        let mut c = Client::new(Scripted {
            out: out.into(),
            chunk: 7,
            sent: vec![],
        });
        let m = c.gestures().unwrap();
        assert_eq!(m.rules.len(), 2);
        assert_eq!(m.rules[1].effects, vec![Effect::Clip, Effect::Start]);
        assert_eq!(m.rules[1].light.unwrap().blinks, 2);
        assert_eq!((m.power_off_tenths, m.countdown_tenths), (45, 15));
    }

    #[test]
    fn old_firmware_says_unsupported() {
        let out = rsp(GET_GESTURES, 1, ENOTSUP, &[]);
        let mut c = Client::new(Scripted {
            out: out.into(),
            chunk: 64,
            sent: vec![],
        });
        assert!(matches!(c.gestures(), Err(DeviceError::Unsupported)));
    }

    #[test]
    fn invalid_map_never_sent() {
        let mut c = Client::new(Scripted {
            out: VecDeque::new(),
            chunk: 64,
            sent: vec![],
        });
        let bad = vec![Rule {
            gesture: Gesture::Click { count: 1 },
            when: When::Always,
            effects: vec![],
            light: None,
        }];
        assert!(matches!(c.set_gestures(40, &bad), Err(DeviceError::Map(_))));
        assert!(c.t.sent.is_empty());
    }
}
