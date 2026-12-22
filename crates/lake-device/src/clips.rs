//! Clips on the Droplet: the LIST entries and the recorded stream format
//! (droplet-device `firmware/droplet/include/pair_encoder.h`, `clip_meta.h`;
//! reference host: `droplet_sync.py` `split_records` / `parse_meta`).
//!
//! A clip's data is a run of frame-pair records, `u16 len_l | u16 len_r |
//! left Opus packet | right Opus packet`, one per 20 ms, with clip stamp
//! records (`0 | u16 len | "DCM1" | ...`) in between.
use serde::Serialize;

pub const FLAG_TRUNCATED: u8 = 0x01;
pub const FLAG_DAMAGED: u8 = 0x02;
/// Being recorded right now: not complete, never synced.
pub const FLAG_OPEN: u8 = 0x04;
pub const FLAG_TIME_APPROX: u8 = 0x08;

const META_MAGIC: u32 = 0x314D_4344; // "DCM1"
const META_NO_PRESS: u32 = 0xFFFF_FFFF;
const MAX_PACKET: usize = 1275;
/// Enough of a clip's head to hold its stamp record.
pub const META_MAX: usize = 36;

/// One LIST entry.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ClipInfo {
    pub id: u32,
    /// Unix seconds by the device clock (approximate if `time_approx`).
    pub start: u32,
    pub duration_ms: u32,
    pub bytes: u32,
    pub flags: u8,
    pub open: bool,
    pub time_approx: bool,
}

pub fn parse_list(p: &[u8]) -> Option<Vec<ClipInfo>> {
    if p.len() < 4 {
        return None;
    }
    let n = u32::from_le_bytes(p[0..4].try_into().unwrap()) as usize;
    if p.len() < 4 + 20 * n {
        return None;
    }
    Some(
        (0..n)
            .map(|i| {
                let b = &p[4 + 20 * i..];
                let u = |k: usize| u32::from_le_bytes(b[k..k + 4].try_into().unwrap());
                let flags = b[16];
                ClipInfo {
                    id: u(0),
                    start: u(4),
                    duration_ms: u(8),
                    bytes: u(12),
                    flags,
                    open: flags & FLAG_OPEN != 0,
                    time_approx: flags & FLAG_TIME_APPROX != 0,
                }
            })
            .collect(),
    )
}

/// The clip stamp record at the start of a clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipMeta {
    /// Cold boots the device had counted when the clip began.
    pub boot_id: u32,
    /// ms since that cold boot at the clip's first sample. With `boot_id`,
    /// unique to the clip: the boot clock only runs forward.
    pub boot_ms: u64,
    pub flags: u32,
    pub prev_id: u32,
    /// Where the button press that made the clip falls, ms from its first sample.
    pub press_ms: Option<u32>,
    size: usize,
}

pub fn parse_meta(s: &[u8]) -> Option<ClipMeta> {
    if s.len() < 32 || s[0] != 0 || s[1] != 0 {
        return None;
    }
    let lr = u16::from_le_bytes([s[2], s[3]]) as usize;
    let u = |k: usize| u32::from_le_bytes(s[k..k + 4].try_into().unwrap());
    if lr < 28 || u(4) != META_MAGIC || s.len() < 4 + lr {
        return None;
    }
    let press = if lr >= 32 { u(32) } else { META_NO_PRESS };
    Some(ClipMeta {
        boot_id: u(8),
        boot_ms: u(12) as u64 | (u(16) as u64) << 32,
        flags: u(24),
        prev_id: u(28),
        press_ms: (press != META_NO_PRESS).then_some(press),
        size: 4 + lr,
    })
}

/// A clip's stream split into its two microphones' Opus packets.
#[derive(Debug, Default, Clone)]
pub struct ClipAudio {
    /// MIC1 (top, in the point).
    pub left: Vec<Vec<u8>>,
    /// MIC2 (bottom).
    pub right: Vec<Vec<u8>>,
    pub meta: Option<ClipMeta>,
    /// Bytes of the stream that parsed; less than its length means a damaged tail.
    pub used: usize,
}

pub fn split_records(s: &[u8]) -> ClipAudio {
    let mut out = ClipAudio {
        meta: parse_meta(s),
        ..Default::default()
    };
    let mut pos = 0;
    while pos + 4 <= s.len() {
        let ll = u16::from_le_bytes([s[pos], s[pos + 1]]) as usize;
        let lr = u16::from_le_bytes([s[pos + 2], s[pos + 3]]) as usize;
        if ll == 0 {
            if let Some(m) = parse_meta(&s[pos..]) {
                pos += m.size;
                continue;
            }
        }
        if ll == 0 || lr == 0 || ll > MAX_PACKET || lr > MAX_PACKET || pos + 4 + ll + lr > s.len() {
            break;
        }
        out.left.push(s[pos + 4..pos + 4 + ll].to_vec());
        out.right.push(s[pos + 4 + ll..pos + 4 + ll + lr].to_vec());
        pos += 4 + ll + lr;
    }
    out.used = pos;
    out
}

/// One microphone of a clip, as the Bluetooth protocol's READ_CHANNEL sends
/// it (droplet-device `docs/BLE.md`): the clip's records in order with the
/// other microphone left out. A stamp record is as in the clip; a frame is
/// `u16 len | u16 0 | Opus packet`.
#[derive(Debug, Default, Clone)]
pub struct ChannelAudio {
    pub packets: Vec<Vec<u8>>,
    pub meta: Option<ClipMeta>,
    /// Bytes of the stream that parsed; less than its length means a torn tail.
    pub used: usize,
}

pub fn split_channel(s: &[u8]) -> ChannelAudio {
    let mut out = ChannelAudio {
        meta: parse_meta(s),
        ..Default::default()
    };
    let mut pos = 0;
    while pos + 4 <= s.len() {
        let len = u16::from_le_bytes([s[pos], s[pos + 1]]) as usize;
        let other = u16::from_le_bytes([s[pos + 2], s[pos + 3]]) as usize;
        if len == 0 {
            match parse_meta(&s[pos..]) {
                Some(m) => {
                    pos += m.size;
                    continue;
                }
                None => break,
            }
        }
        if other != 0 || len > MAX_PACKET || pos + 4 + len > s.len() {
            break;
        }
        out.packets.push(s[pos + 4..pos + 4 + len].to_vec());
        pos += 4 + len;
    }
    out.used = pos;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(press: u32) -> Vec<u8> {
        let mut v = vec![0, 0, 32, 0];
        for x in [META_MAGIC, 7, 1000, 0, 1_700_000_000, 0, 3, press] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v
    }

    fn pair(l: &[u8], r: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&(l.len() as u16).to_le_bytes());
        v.extend_from_slice(&(r.len() as u16).to_le_bytes());
        v.extend_from_slice(l);
        v.extend_from_slice(r);
        v
    }

    #[test]
    fn splits_pairs_and_skips_stamps() {
        let mut s = meta(2500);
        s.extend(pair(&[1, 2, 3], &[4, 5]));
        s.extend(meta(META_NO_PRESS));
        s.extend(pair(&[6], &[7, 8, 9]));
        s.extend_from_slice(&[9, 0, 9]); // torn tail
        let a = split_records(&s);
        assert_eq!(a.left, vec![vec![1, 2, 3], vec![6]]);
        assert_eq!(a.right, vec![vec![4, 5], vec![7, 8, 9]]);
        assert_eq!(a.meta.as_ref().unwrap().press_ms, Some(2500));
        assert_eq!(a.meta.as_ref().unwrap().boot_id, 7);
        assert_eq!(a.used, s.len() - 3);
    }

    #[test]
    fn splits_one_channel_and_skips_stamps() {
        let one = |f: &[u8]| {
            let mut v = (f.len() as u16).to_le_bytes().to_vec();
            v.extend_from_slice(&[0, 0]);
            v.extend_from_slice(f);
            v
        };
        let mut s = meta(2500);
        s.extend(one(&[1, 2, 3]));
        s.extend(meta(META_NO_PRESS));
        s.extend(one(&[6]));
        let whole = s.len();
        s.extend_from_slice(&[9, 0, 0, 0, 1]); // torn tail
        let a = split_channel(&s);
        assert_eq!(a.packets, vec![vec![1, 2, 3], vec![6]]);
        assert_eq!(a.meta.as_ref().unwrap().press_ms, Some(2500));
        assert_eq!(a.used, whole);
        // a whole clip is not a channel stream: it stops at the first pair
        let mut clip = meta(0);
        clip.extend(pair(&[1], &[2]));
        assert!(split_channel(&clip).packets.is_empty());
    }

    #[test]
    fn list_entries() {
        let mut p = 2u32.to_le_bytes().to_vec();
        for (id, flags) in [(5u32, 0u8), (6, FLAG_OPEN | FLAG_TIME_APPROX)] {
            for x in [id, 1_700_000_000 + id, 30_000, 120_000] {
                p.extend_from_slice(&x.to_le_bytes());
            }
            p.extend_from_slice(&[flags, 0, 0, 0]);
        }
        let l = parse_list(&p).unwrap();
        assert_eq!(l.len(), 2);
        assert!(!l[0].open && l[1].open && l[1].time_approx);
        assert_eq!(l[1].bytes, 120_000);
        assert!(parse_list(&p[..30]).is_none());
    }
}
