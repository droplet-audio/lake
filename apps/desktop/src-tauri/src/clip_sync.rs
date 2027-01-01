//! Copying clips from a Droplet into the library, with one rule above all:
//! a clip is never lost. Nothing here knows about USB or the app; it works
//! on a [`ClipSource`], so the tests run it against a model of the device.
//!
//! A clip is removed from the Droplet only after all of this holds:
//!   1. every byte arrived (each chunk CRC-checked by the device client) and
//!      the stream parses to its last byte;
//!   2. the device's own bytes are in `raw/`, flushed to the disk, and read
//!      back from it with the same SHA-256;
//!   3. the FLAC is written, flushed, and read back sample for sample;
//!   4. the clip is in the ledger (`synced.txt`), flushed.
//!
//! No file is ever overwritten with different content. The device numbers
//! clips from what it holds, so after a sync that empties it the next clip
//! is "clip 1" again; a clip is therefore told apart by its stamp (boot count
//! and boot clock, which only move forward), not by its number.
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use lake_core::clip_note::ClipNote;
use lake_core::library::{self, sha256_bytes};
use lake_device::clips::{parse_meta, FLAG_DAMAGED, META_MAX};
use lake_device::{ClipInfo, ClipMeta, DeviceStatus};

/// What the sync needs from a Droplet.
pub trait ClipSource {
    fn serial(&mut self) -> Result<Option<String>, String>;
    fn status(&mut self) -> Result<DeviceStatus, String>;
    fn clips(&mut self) -> Result<Vec<ClipInfo>, String>;
    fn stamp(&mut self, c: &ClipInfo) -> Result<Option<ClipMeta>, String>;
    fn read(&mut self, c: &ClipInfo, progress: &mut dyn FnMut(u32)) -> Result<Vec<u8>, String>;
    fn delete(&mut self, c: &ClipInfo) -> Result<(), String>;
    fn set_time(&mut self, unix_s: u32) -> Result<(), String>;
}

/// A Droplet over any transport, without the caching the app adds.
impl<T: lake_device::Transport> ClipSource for lake_device::Client<T> {
    fn serial(&mut self) -> Result<Option<String>, String> {
        Ok(lake_device::Client::serial(self))
    }
    fn status(&mut self) -> Result<DeviceStatus, String> {
        lake_device::Client::status(self).map_err(|e| e.to_string())
    }
    fn clips(&mut self) -> Result<Vec<ClipInfo>, String> {
        lake_device::Client::clips(self).map_err(|e| e.to_string())
    }
    fn stamp(&mut self, c: &ClipInfo) -> Result<Option<ClipMeta>, String> {
        self.clip_stamp(c).map_err(|e| e.to_string())
    }
    fn read(&mut self, c: &ClipInfo, progress: &mut dyn FnMut(u32)) -> Result<Vec<u8>, String> {
        self.read_clip(c, progress).map_err(|e| e.to_string())
    }
    fn delete(&mut self, c: &ClipInfo) -> Result<(), String> {
        self.delete_clip(c).map_err(|e| e.to_string())
    }
    fn set_time(&mut self, unix_s: u32) -> Result<(), String> {
        lake_device::Client::set_time(self, unix_s).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub imported: usize,
    pub deleted: usize,
    /// Copied but left on the device (deleting was off, or the copy was not whole).
    pub kept: usize,
    pub errors: Vec<String>,
    /// False when the Droplet could not be listed at all (worth another try).
    pub reached: bool,
}

pub fn droplet_dir(root: &Path) -> PathBuf {
    root.join("droplet")
}

/// `<library>/droplet/<serial>/`: one folder per Droplet.
pub fn clip_dir(root: &Path, serial: Option<&str>) -> PathBuf {
    let s: String = serial
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    droplet_dir(root).join(if s.is_empty() { "unknown".into() } else { s })
}

pub fn read_lines(path: &Path) -> HashSet<String> {
    library::read_to_string(path)
        .map(|t| {
            t.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Adds a line and flushes it to the disk.
pub fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    library::append_durable(path, format!("{line}\n").as_bytes())
        .map_err(|e| std::io::Error::other(format!("{e:#}")))
}

/// The clips Lake already holds, from `synced.txt` in the Droplet's folder
/// (and `<library>/droplet/synced.txt` from before clips were kept per Droplet).
pub struct Ledger {
    lines: HashSet<String>,
    /// Folders whose `raw/` may hold a clip named the old way.
    raw_dirs: Vec<PathBuf>,
}

fn stamp_key(stamp: Option<&ClipMeta>) -> String {
    match stamp {
        Some(m) => format!("{} {}", m.boot_id, m.boot_ms),
        None => "- -".into(),
    }
}

/// A ledger line: the clip's address on the device, its size and its stamp.
fn ledger_key(c: &ClipInfo, stamp: Option<&ClipMeta>) -> String {
    format!("v2 {} {} {} {}", c.start, c.id, c.bytes, stamp_key(stamp))
}

impl Ledger {
    pub fn load(root: &Path, dir: &Path) -> Ledger {
        let mut lines = read_lines(&dir.join("synced.txt"));
        lines.extend(read_lines(&droplet_dir(root).join("synced.txt")));
        Ledger {
            lines,
            raw_dirs: vec![dir.join("raw"), droplet_dir(root).join("raw")],
        }
    }

    /// Whether Lake holds this very clip. A line written before clips were
    /// told apart by their stamp ("start id") counts only if the raw copy it
    /// stands for is there, as long as the clip, and carries the same stamp:
    /// the same number and time can come round again for a different clip.
    pub fn has(&self, c: &ClipInfo, stamp: Option<&ClipMeta>) -> bool {
        if self.lines.contains(&ledger_key(c, stamp)) {
            return true;
        }
        if !self.lines.contains(&format!("{} {}", c.start, c.id)) {
            return false;
        }
        self.raw_dirs.iter().any(|d| {
            let p = d.join(format!("{}_{}.drp", c.start, c.id));
            // through the library's door: in a protected library the copy
            // is a locked file, longer than the clip and not readable as it is
            let Ok(mut f) = library::open(&p) else {
                return false;
            };
            let Ok(len) = f.seek(SeekFrom::End(0)) else {
                return false;
            };
            if len != c.bytes as u64 {
                return false;
            }
            let mut head = vec![0u8; META_MAX.min(len as usize)];
            let read = f
                .seek(SeekFrom::Start(0))
                .and_then(|_| f.read_exact(&mut head))
                .is_ok();
            read && stamp_key(parse_meta(&head).as_ref()) == stamp_key(stamp)
        })
    }
}

/// When the clip started and whether that is a guess. A clip stamped before
/// the clock was set carries the device's estimate; if the device has not
/// restarted since, its boot clock places the clip exactly on this
/// computer's clock (as droplet_sync.py does).
///
/// A Droplet that lost power since (a flat cell, or one that runs from a
/// cable and was moved to this computer) forgot the time with it: its
/// estimate is the last time it knew plus the seconds it has run since,
/// which is the earliest the clip can be and may be days early. Such a clip
/// ended before the Droplet came on again, so it is placed at the latest it
/// can have started, still as a guess: right when the Droplet was plugged in
/// here soon after the recording, and where the person looks for a clip
/// that has just come in. The device's own estimate stays in `synced.txt`
/// and in the name the clip's bytes have under `raw/`, which the clip's
/// note keeps (`raw`) once the import has moved them.
pub fn clip_start(
    c: &ClipInfo,
    stamp: Option<&ClipMeta>,
    status: Option<&DeviceStatus>,
    now_unix: u32,
) -> (u32, bool) {
    if !c.time_approx {
        return (c.start, false);
    }
    if let (Some(m), Some(st)) = (stamp, status) {
        if let (Some(boot_id), Some(boot_ms)) = (st.boot_id, st.boot_ms) {
            if boot_id == m.boot_id && boot_ms >= m.boot_ms {
                let ago = ((boot_ms - m.boot_ms) / 1000).min(now_unix as u64) as u32;
                return (now_unix - ago, false);
            }
            if boot_id != m.boot_id {
                let on_for = boot_ms / 1000 + u64::from(c.duration_ms / 1000);
                let latest = (now_unix as u64).saturating_sub(on_for) as u32;
                return (latest.max(c.start), true);
            }
        }
    }
    (c.start, true)
}

pub fn clip_name(start: u32, estimated: bool, id: u32) -> String {
    if start < 1_000_000_000 {
        return format!("Droplet clip {id}");
    }
    let t = jiff::Timestamp::from_second(start as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H.%M.%S")
                .to_string()
        })
        .unwrap_or_else(|_| start.to_string());
    format!("Droplet {}{t}", if estimated { "~" } else { "" })
}

/// Writes `data` to `path` through a temporary file, flushed to the disk,
/// then reads it back from the disk and checks it is what was written. In a
/// protected library (docs/VAULT.md) the file is locked as it is written and
/// read back through the library's key.
fn write_durable(path: &Path, data: &[u8]) -> Result<(), String> {
    library::write_durable(path, data).map_err(|e| format!("{e:#}"))
}

/// Stores the device's bytes under `raw/`. A file of that name with other
/// content is left alone and the clip gets a name of its own.
fn store_raw(raw_dir: &Path, stem: &str, data: &[u8], sha: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(raw_dir).map_err(|e| format!("{}: {e}", raw_dir.display()))?;
    for name in [format!("{stem}.drp"), format!("{stem}_{}.drp", &sha[..12])] {
        let p = raw_dir.join(&name);
        match library::read(&p) {
            Ok(have) if have == data => return Ok(p),
            Ok(_) => continue,
            Err(_) => {
                write_durable(&p, data)?;
                return Ok(p);
            }
        }
    }
    Err(format!(
        "{stem}: a different clip is stored under both of its names"
    ))
}

/// The FLAC path for a clip: its name, or "name (2)", "name (3)"... if that
/// is another clip's. A file whose note names this clip's bytes is this clip
/// from an earlier, unfinished sync, and is written again in place.
fn free_flac(dir: &Path, name: &str, sha: &str) -> PathBuf {
    for n in 1u32.. {
        let p = dir.join(if n == 1 {
            format!("{name}.flac")
        } else {
            format!("{name} ({n}).flac")
        });
        let note = ClipNote::read(&p);
        let taken = p.exists() || ClipNote::path_for(&p).exists();
        if !taken || note.is_some_and(|k| k.raw_sha256 == sha) {
            return p;
        }
    }
    unreachable!()
}

/// Both microphones to `flac` as `lake_audio::droplet::write_clip` makes
/// the file, written like every other copy of a clip (so locked in a
/// protected library), then decoded from the disk and checked sample for
/// sample.
fn write_flac(flac: &Path, left: &[Vec<u8>], right: &[Vec<u8>]) -> anyhow::Result<()> {
    use lake_audio::droplet::{clip_samples, flac_bytes, same_clip, RATE};
    let pcm = clip_samples(left, right)?;
    library::write_durable(flac, &flac_bytes(RATE, &pcm)?)?;
    let back = library::decode(flac).map_err(|e| e.context("read back the written clip"))?;
    same_clip(flac, &back, &pcm)
}

struct Copied {
    flac: PathBuf,
    /// Verified end to end: safe to remove from the device.
    whole: bool,
}

#[allow(clippy::too_many_arguments)]
fn copy_clip(
    src: &mut dyn ClipSource,
    dir: &Path,
    serial: Option<&str>,
    c: &ClipInfo,
    stamp: Option<&ClipMeta>,
    status: Option<&DeviceStatus>,
    now_unix: u32,
    on_bytes: &mut dyn FnMut(u32),
) -> Result<Copied, String> {
    let (start, estimated) = clip_start(c, stamp, status, now_unix);
    let name = clip_name(start, estimated, c.id);
    let data = src.read(c, on_bytes).map_err(|e| format!("{name}: {e}"))?;
    if data.len() != c.bytes as usize {
        return Err(format!("{name}: got {} of {} bytes", data.len(), c.bytes));
    }
    let audio = lake_device::split_records(&data);
    // the clip that was read must be the clip that was listed
    if stamp_key(audio.meta.as_ref()) != stamp_key(stamp) {
        return Err(format!(
            "{name}: the clip changed on the Droplet while it was copied"
        ));
    }
    let sha = sha256_bytes(&data);
    // the device's own bytes first: whatever happens next, the clip is safe
    let stem = match stamp {
        Some(m) => format!("{}_{}_{}_{}", c.start, c.id, m.boot_id, m.boot_ms),
        None => format!("{}_{}_{}", c.start, c.id, &sha[..12]),
    };
    let raw = store_raw(&dir.join("raw"), &stem, &data, &sha)?;
    if audio.left.is_empty() {
        return Err(format!(
            "{name}: no audio in the clip (its bytes are kept in raw/)"
        ));
    }
    let flac = free_flac(dir, &name, &sha);
    write_flac(&flac, &audio.left, &audio.right).map_err(|e| format!("{name}: {e:#}"))?;
    let note = ClipNote {
        serial: serial.map(str::to_string),
        clip_id: c.id,
        start_unix: start,
        start_estimated: estimated,
        duration_ms: (audio.left.len() as u32).saturating_mul(20),
        press_ms: audio.meta.as_ref().and_then(|m| m.press_ms),
        boot_id: stamp.map(|m| m.boot_id),
        boot_ms: stamp.map(|m| m.boot_ms),
        raw: format!(
            "raw/{}",
            raw.file_name().and_then(|n| n.to_str()).unwrap_or_default()
        ),
        raw_sha256: sha,
    };
    let json = serde_json::to_vec_pretty(&note).map_err(|e| e.to_string())?;
    write_durable(&ClipNote::path_for(&flac), &json)?;
    Ok(Copied {
        flac,
        whole: audio.used == data.len() && c.flags & FLAG_DAMAGED == 0,
    })
}

/// Which of the listed clips Lake already holds (same order). Open clips
/// (being recorded) are never held.
pub fn held(
    src: &mut dyn ClipSource,
    root: &Path,
    serial: Option<&str>,
    clips: &[ClipInfo],
) -> Vec<bool> {
    let ledger = Ledger::load(root, &clip_dir(root, serial));
    clips
        .iter()
        .map(|c| !c.open && matches!(src.stamp(c), Ok(s) if ledger.has(c, s.as_ref())))
        .collect()
}

/// Copies every finished clip Lake does not hold into
/// `<root>/droplet/<serial>/`, hands each FLAC to `queue` for import, and with
/// `delete` removes a clip from the Droplet once its copy is verified.
/// `progress(index, total, bytes, clip_bytes)` reports the copy under way.
pub fn sync_clips(
    src: &mut dyn ClipSource,
    root: &Path,
    delete: bool,
    now_unix: u32,
    progress: &mut dyn FnMut(usize, usize, u32, u32),
    queue: &mut dyn FnMut(PathBuf) -> Result<(), String>,
) -> Summary {
    let mut sum = Summary::default();
    let (serial, list) = match src.serial().and_then(|s| Ok((s, src.clips()?))) {
        Ok(v) => v,
        Err(e) => {
            sum.errors.push(e);
            return sum;
        }
    };
    sum.reached = true;
    let status = src.status().ok();
    let dir = clip_dir(root, serial.as_deref());
    let ledger = Ledger::load(root, &dir);
    let mut todo = Vec::new();
    for c in list.into_iter().filter(|c| !c.open) {
        match src.stamp(&c) {
            Ok(stamp) if ledger.has(&c, stamp.as_ref()) => {}
            Ok(stamp) => todo.push((c, stamp)),
            Err(e) => sum.errors.push(format!("clip {}: {e}", c.id)),
        }
    }
    let total = todo.len();
    for (i, (c, stamp)) in todo.iter().enumerate() {
        progress(i + 1, total, 0, c.bytes);
        let mut last = 0u32;
        let mut on = |n: u32| {
            if n.saturating_sub(last) >= 256 * 1024 || n == c.bytes {
                last = n;
                progress(i + 1, total, n, c.bytes);
            }
        };
        let copied = std::fs::create_dir_all(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))
            .and_then(|_| {
                copy_clip(
                    src,
                    &dir,
                    serial.as_deref(),
                    c,
                    stamp.as_ref(),
                    status.as_ref(),
                    now_unix,
                    &mut on,
                )
            });
        let copied = match copied {
            Ok(k) => k,
            Err(e) => {
                sum.errors.push(e);
                continue;
            }
        };
        let name = copied
            .flac
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("clip")
            .to_string();
        // in the ledger before anything else happens to it: from here on the
        // copy is found again (and imported at the next start if need be)
        if let Err(e) = append_line(&dir.join("synced.txt"), &ledger_key(c, stamp.as_ref())) {
            sum.errors
                .push(format!("{name}: copied, but not noted in synced.txt: {e}"));
            sum.kept += 1;
            continue;
        }
        sum.imported += 1;
        if let Err(e) = queue(copied.flac) {
            sum.errors.push(format!(
                "{name}: copied; it will be imported when Lake next starts ({e})"
            ));
        }
        if !delete {
            sum.kept += 1;
        } else if !copied.whole {
            sum.errors.push(format!(
                "{name}: part of the clip is damaged on the Droplet, so it was left there"
            ));
            sum.kept += 1;
        } else {
            match src.delete(c) {
                Ok(()) => sum.deleted += 1,
                Err(e) => {
                    sum.errors.push(format!(
                        "{name}: copied, but not removed from the Droplet: {e}"
                    ));
                    sum.kept += 1;
                }
            }
        }
    }
    // Last, so the clips above were placed by the clock they were stamped
    // with: give the Droplet this computer's time, so later clips are exact.
    if let Some(st) = &status {
        if st.time_approx || st.unix_now.abs_diff(now_unix) > 2 {
            let _ = src.set_time(now_unix);
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Droplet as the firmware behaves: clips are numbered from what is
    /// stored (so numbers repeat once clips are deleted), the boot clock
    /// only runs forward.
    struct Fake {
        clips: Vec<(ClipInfo, Vec<u8>)>,
        boot_id: u32,
        boot_ms: u64,
        unix: u32,
        approx: bool,
        fail_delete: bool,
        set_time: Option<u32>,
    }

    fn opus_pair(enc: &mut opus::Encoder, amp: f32, k: usize) -> Vec<u8> {
        let pcm: Vec<i16> = (0..320)
            .map(|i| (((k * 320 + i) as f32 * 0.17).sin() * amp) as i16)
            .collect();
        let l = enc.encode_vec(&pcm, 400).unwrap();
        let mut v = Vec::new();
        v.extend_from_slice(&(l.len() as u16).to_le_bytes());
        v.extend_from_slice(&(l.len() as u16).to_le_bytes());
        v.extend_from_slice(&l);
        v.extend_from_slice(&l);
        v
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                clips: Vec::new(),
                boot_id: 7,
                boot_ms: 60_000,
                unix: 1_797_767_000,
                approx: false,
                fail_delete: false,
                set_time: None,
            }
        }

        /// Records a clip of `frames` x 20 ms.
        fn record(&mut self, frames: usize, amp: f32) -> ClipInfo {
            let id = self.clips.iter().map(|c| c.0.id).max().unwrap_or(0) + 1;
            let mut s = vec![0, 0, 32, 0];
            for x in [
                0x314D_4344u32,
                self.boot_id,
                self.boot_ms as u32,
                (self.boot_ms >> 32) as u32,
                0,
                0,
                0,
                1_500,
            ] {
                s.extend_from_slice(&x.to_le_bytes());
            }
            let mut enc =
                opus::Encoder::new(16_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
            for k in 0..frames {
                s.extend(opus_pair(&mut enc, amp, k));
            }
            let info = ClipInfo {
                id,
                start: self.unix,
                duration_ms: frames as u32 * 20,
                bytes: s.len() as u32,
                flags: if self.approx { 0x08 } else { 0 },
                open: false,
                time_approx: self.approx,
            };
            self.clips.push((info.clone(), s));
            self.boot_ms += frames as u64 * 20 + 5_000;
            info
        }

        /// Power off and on: clip numbers start again from what is stored.
        fn cold_boot(&mut self) {
            self.boot_id += 1;
            self.boot_ms = 0;
        }

        fn find(&self, c: &ClipInfo) -> Result<&(ClipInfo, Vec<u8>), String> {
            self.clips
                .iter()
                .find(|k| k.0.id == c.id && k.0.start == c.start)
                .ok_or_else(|| "the Droplet refused it (status -2)".to_string())
        }
    }

    impl ClipSource for Fake {
        fn serial(&mut self) -> Result<Option<String>, String> {
            Ok(Some("AB12".into()))
        }
        fn status(&mut self) -> Result<DeviceStatus, String> {
            Ok(DeviceStatus {
                recording: false,
                error: false,
                preroll_on: true,
                usb_power: true,
                charging: false,
                battery_mv: None,
                battery_color: None,
                preroll_s: None,
                preroll_min_s: None,
                preroll_max_s: None,
                led_pct: None,
                free_s: None,
                time_approx: self.approx,
                unix_now: self.unix,
                boot_id: Some(self.boot_id),
                boot_ms: Some(self.boot_ms),
            })
        }
        fn clips(&mut self) -> Result<Vec<ClipInfo>, String> {
            Ok(self.clips.iter().map(|c| c.0.clone()).collect())
        }
        fn stamp(&mut self, c: &ClipInfo) -> Result<Option<ClipMeta>, String> {
            let d = &self.find(c)?.1;
            Ok(parse_meta(&d[..META_MAX.min(d.len())]))
        }
        fn read(&mut self, c: &ClipInfo, p: &mut dyn FnMut(u32)) -> Result<Vec<u8>, String> {
            let d = self.find(c)?.1.clone();
            p(d.len() as u32);
            Ok(d)
        }
        fn delete(&mut self, c: &ClipInfo) -> Result<(), String> {
            if self.fail_delete {
                return Err("the Droplet did not answer in time".into());
            }
            self.find(c)?;
            self.clips
                .retain(|k| !(k.0.id == c.id && k.0.start == c.start));
            Ok(())
        }
        fn set_time(&mut self, t: u32) -> Result<(), String> {
            self.set_time = Some(t);
            self.unix = t;
            self.approx = false;
            Ok(())
        }
    }

    fn run(f: &mut Fake, root: &Path, delete: bool) -> (Summary, Vec<PathBuf>) {
        let mut queued = Vec::new();
        let now = f.unix + 1;
        let s = sync_clips(f, root, delete, now, &mut |_, _, _, _| {}, &mut |p| {
            queued.push(p);
            Ok(())
        });
        (s, queued)
    }

    fn flacs(root: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(clip_dir(root, Some("AB12")))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".flac"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn copies_verifies_then_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        f.record(50, 3000.0);
        f.unix += 100;
        f.record(60, 3000.0);
        let (s, queued) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, s.deleted, s.kept), (2, 2, 0), "{:?}", s.errors);
        assert!(s.errors.is_empty() && s.reached);
        assert!(f.clips.is_empty());
        assert_eq!(queued.len(), 2);
        let dir = clip_dir(tmp.path(), Some("AB12"));
        for q in &queued {
            let note = ClipNote::read(q).unwrap();
            let raw = std::fs::read(dir.join(&note.raw)).unwrap();
            assert_eq!(sha256_bytes(&raw), note.raw_sha256);
            assert_eq!(note.serial.as_deref(), Some("AB12"));
            assert_eq!(note.press_ms, Some(1_500));
            assert!(!note.start_estimated);
        }
        // nothing left to do
        let (s2, q2) = run(&mut f, tmp.path(), true);
        assert_eq!((s2.imported, q2.len()), (0, 0));
    }

    /// The case the first version lost: the device is emptied by a sync,
    /// restarts, and numbers its next clip 1 again, at a clock reading the
    /// same second as before.
    #[test]
    fn a_reused_clip_number_is_a_new_clip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        let first = f.record(50, 3000.0);
        let (s, q) = run(&mut f, tmp.path(), true);
        assert_eq!(s.deleted, 1);
        let first_flac = std::fs::read(&q[0]).unwrap();
        f.cold_boot();
        let second = f.record(80, 9000.0);
        assert_eq!((first.id, first.start), (second.id, second.start));
        let before = held(
            &mut f,
            tmp.path(),
            Some("AB12"),
            std::slice::from_ref(&second),
        );
        assert_eq!(before, [false]);
        let (s, q2) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, s.deleted), (1, 1), "{:?}", s.errors);
        // both clips are in the library, each under a name of its own
        assert_ne!(q[0], q2[0]);
        assert_eq!(std::fs::read(&q[0]).unwrap(), first_flac);
        assert_eq!(flacs(tmp.path()).len(), 2);
        assert_eq!(
            std::fs::read_dir(clip_dir(tmp.path(), Some("AB12")).join("raw"))
                .unwrap()
                .count(),
            2
        );
    }

    #[test]
    fn an_old_ledger_line_counts_only_with_its_raw_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = clip_dir(tmp.path(), Some("AB12"));
        let mut f = Fake::new();
        let c = f.record(50, 3000.0);
        // as Lake wrote it before: "start id" and raw/<start>_<id>.drp
        std::fs::create_dir_all(dir.join("raw")).unwrap();
        std::fs::write(dir.join("synced.txt"), format!("{} {}\n", c.start, c.id)).unwrap();
        std::fs::write(
            dir.join("raw").join(format!("{}_{}.drp", c.start, c.id)),
            &f.clips[0].1,
        )
        .unwrap();
        assert_eq!(
            held(&mut f, tmp.path(), Some("AB12"), std::slice::from_ref(&c)),
            [true]
        );
        // the same number and second, another clip: not held, copied, and the
        // old raw file is not overwritten
        f.clips.clear();
        f.cold_boot();
        let c2 = f.record(70, 5000.0);
        assert_eq!((c.id, c.start), (c2.id, c2.start));
        assert_eq!(
            held(&mut f, tmp.path(), Some("AB12"), std::slice::from_ref(&c2)),
            [false]
        );
        let old_raw = std::fs::read(dir.join("raw").join(format!("{}_{}.drp", c.start, c.id)));
        let (s, _) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, s.deleted), (1, 1), "{:?}", s.errors);
        assert_eq!(
            std::fs::read(dir.join("raw").join(format!("{}_{}.drp", c.start, c.id))).unwrap(),
            old_raw.unwrap()
        );
    }

    #[test]
    fn a_failed_delete_keeps_the_clip_and_is_not_copied_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        f.record(50, 3000.0);
        f.fail_delete = true;
        let (s, _) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, s.deleted, s.kept), (1, 0, 1));
        assert_eq!(f.clips.len(), 1);
        f.fail_delete = false;
        let (s, q) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, q.len()), (0, 0));
        assert_eq!(flacs(tmp.path()).len(), 1);
    }

    #[test]
    fn a_clip_that_does_not_parse_to_its_end_stays_on_the_droplet() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        f.record(50, 3000.0);
        // a torn tail: three bytes that are no record
        f.clips[0].1.extend_from_slice(&[9, 0, 9]);
        f.clips[0].0.bytes += 3;
        let (s, _) = run(&mut f, tmp.path(), true);
        assert_eq!((s.deleted, s.kept), (0, 1), "{:?}", s.errors);
        assert_eq!(f.clips.len(), 1);
        assert_eq!(s.errors.len(), 1);
    }

    #[test]
    fn an_interrupted_sync_resumes_without_a_second_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        f.record(50, 3000.0);
        // copied, then Lake died before the ledger line: files, no line
        let (_, q) = run(&mut f, tmp.path(), false);
        let dir = clip_dir(tmp.path(), Some("AB12"));
        std::fs::remove_file(dir.join("synced.txt")).unwrap();
        let (s, q2) = run(&mut f, tmp.path(), true);
        assert_eq!((s.imported, s.deleted), (1, 1), "{:?}", s.errors);
        assert_eq!(q, q2);
        assert_eq!(flacs(tmp.path()).len(), 1);
    }

    #[test]
    fn an_unset_clock_is_corrected_by_the_boot_clock_and_then_set() {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fake::new();
        f.approx = true;
        f.unix = 1_700_000_000; // the device's stale guess
        let c = f.record(50, 3000.0); // 6 s of boot clock pass after its start
        let now = 1_797_767_000;
        let mut queued = Vec::new();
        let s = sync_clips(
            &mut f,
            tmp.path(),
            false,
            now,
            &mut |_, _, _, _| {},
            &mut |p| {
                queued.push(p);
                Ok(())
            },
        );
        assert_eq!(s.imported, 1, "{:?}", s.errors);
        let note = ClipNote::read(&queued[0]).unwrap();
        assert_eq!(note.start_unix, now - 6);
        assert!(!note.start_estimated);
        assert_eq!(f.set_time, Some(now));
        // after a restart the boot clock no longer reaches the clip: it ended
        // before the Droplet came on again (66 s ago), which is a guess too
        let st = DeviceStatus {
            boot_id: Some(99),
            ..f.status().unwrap()
        };
        let stamp = parse_meta(&f.clips[0].1[..36]);
        assert_eq!(
            clip_start(&c, stamp.as_ref(), Some(&st), now),
            (now - 66 - 1, true)
        );
        assert!(clip_name(c.start, true, 1).starts_with("Droplet ~"));
    }

    /// The Droplet lost its clock (flat battery), was switched on days later,
    /// recorded, and lost power again before it reached this computer. Its
    /// own guess is the last time it knew plus the seconds it has run since.
    #[test]
    fn a_clip_from_an_earlier_power_cycle_is_dated_just_before_this_one() {
        let tmp = tempfile::tempdir().unwrap();
        earlier_power_cycle(tmp.path());
    }

    fn earlier_power_cycle(root: &Path) {
        let mut f = Fake::new();
        f.approx = true;
        f.unix = 1_797_822_405; // nine days before `now`
        let c = f.record(100, 3000.0); // 2 s
        f.cold_boot();
        f.boot_ms = 4_000;
        f.unix += 6;
        let now = 1_798_580_711;
        let mut queued = Vec::new();
        let s = sync_clips(&mut f, root, false, now, &mut |_, _, _, _| {}, &mut |p| {
            queued.push(p);
            Ok(())
        });
        assert_eq!(s.imported, 1, "{:?}", s.errors);
        let note = ClipNote::read(&queued[0]).unwrap();
        // on 4 s ago, and the 2 s clip ended before that
        assert_eq!(note.start_unix, now - 4 - 2);
        assert!(note.start_estimated);
        assert!(flacs(root)[0].starts_with("Droplet ~"));
        // the Droplet's own guess stays in the name of its bytes
        assert!(note.raw.starts_with("raw/1797822405_"), "{}", note.raw);
        assert_eq!(f.set_time, Some(now));

        let st = f.status().unwrap();
        let stamp = parse_meta(&f.clips[0].1[..36]);
        // a guess later than that is not moved back
        let late = ClipInfo {
            start: now - 1,
            ..c.clone()
        };
        assert_eq!(
            clip_start(&late, stamp.as_ref(), Some(&st), now),
            (now - 1, true)
        );
        // without a stamp, or a Droplet that does not say which power cycle
        // it is in, nothing says the clip is from an earlier one
        assert_eq!(clip_start(&c, None, Some(&st), now), (c.start, true));
        let old = DeviceStatus {
            boot_id: None,
            boot_ms: None,
            ..st
        };
        assert_eq!(
            clip_start(&c, stamp.as_ref(), Some(&old), now),
            (c.start, true)
        );
    }

    #[test]
    fn clips_are_kept_per_droplet() {
        let root = Path::new("/lib");
        assert_eq!(
            clip_dir(root, Some("2CE413F1A9BF090D")),
            Path::new("/lib/droplet/2CE413F1A9BF090D")
        );
        assert_eq!(clip_dir(root, Some("../x")), Path::new("/lib/droplet/x"));
        assert_eq!(clip_dir(root, None), Path::new("/lib/droplet/unknown"));
    }

    /// The whole path against the firmware's own request handler and clip
    /// store (droplet-device `offload_sim`; set DROPLET_SIM to its path).
    #[test]
    fn sync_against_the_firmware_handler() {
        let Ok(sim) = std::env::var("DROPLET_SIM") else {
            eprintln!("DROPLET_SIM not set: skipped");
            return;
        };
        let connect = |args: &[&str]| {
            lake_device::Client::new(lake_device::PipeTransport::spawn(&sim, args).unwrap())
        };
        let tmp = tempfile::tempdir().unwrap();
        let now = 1_797_767_000;
        let mut queued = Vec::new();
        let mut c = connect(&[]);
        let listed = lake_device::Client::clips(&mut c).unwrap();
        let s = sync_clips(
            &mut c,
            tmp.path(),
            true,
            now,
            &mut |_, _, _, _| {},
            &mut |p| {
                queued.push(p);
                Ok(())
            },
        );
        assert!(s.errors.is_empty(), "{:?}", s.errors);
        // four finished clips copied and removed; the one being recorded stays
        assert_eq!((s.imported, s.deleted, s.kept), (4, 4, 0));
        let left = lake_device::Client::clips(&mut c).unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].open);
        // the clock was an estimate: it is this computer's now
        let st = lake_device::Client::status(&mut c).unwrap();
        assert!(!st.time_approx);
        assert!(st.unix_now.abs_diff(now) <= 2);
        let dir = clip_dir(tmp.path(), None);
        for (q, info) in queued.iter().zip(&listed) {
            let note = ClipNote::read(q).unwrap();
            assert_eq!(note.clip_id, info.id);
            assert!(note.boot_id.is_some());
            let raw = std::fs::read(dir.join(&note.raw)).unwrap();
            assert_eq!(raw.len() as u32, info.bytes);
            let a = lake_audio::decode::decode_file(q).unwrap();
            assert_eq!(a.channels.len(), 2);
            assert!((a.duration_ms() as i64 + 80 - info.duration_ms as i64).abs() <= 40);
        }
        // the approximate clip is from an earlier boot: its time stays a guess
        let approx: Vec<bool> = queued
            .iter()
            .map(|q| ClipNote::read(q).unwrap().start_estimated)
            .collect();
        assert_eq!(approx, [false, false, false, true]);
        // the same device again with everything still on it (as if the
        // deletes had never happened): all four are known, nothing is copied
        let mut again = connect(&[]);
        let s2 = sync_clips(
            &mut again,
            tmp.path(),
            true,
            now,
            &mut |_, _, _, _| {},
            &mut |_| panic!("copied a clip Lake already holds"),
        );
        assert_eq!((s2.imported, s2.errors.len()), (0, 0));
        // a clip the device cannot deliver whole is not copied and not deleted
        let tmp2 = tempfile::tempdir().unwrap();
        let mut bad = connect(&["--read-limit", &format!("{}:{}", listed[1].id, 4096)]);
        let s3 = sync_clips(
            &mut bad,
            tmp2.path(),
            true,
            now,
            &mut |_, _, _, _| {},
            &mut |_| Ok(()),
        );
        assert_eq!((s3.imported, s3.deleted), (3, 3), "{:?}", s3.errors);
        assert_eq!(s3.errors.len(), 1);
        let left = lake_device::Client::clips(&mut bad).unwrap();
        assert!(left.iter().any(|k| k.id == listed[1].id));
    }

    /// The same in a protected library (docs/VAULT.md).
    mod protected {
        use super::*;
        use lake_core::vault::{self, switch, Key, Vault};
        use lake_core::Library;

        /// A library protected with a key of its own, unlocked, and the key.
        fn library(tmp: &Path) -> (Library, Key) {
            let lib = Library::open_or_create(tmp.join("Lake")).unwrap();
            let key = Key::generate();
            switch::turn_on_from(&lib, &key, Vault::new(&key), None, &mut |_| true).unwrap();
            (lib, key)
        }

        /// Every file under `dir`, by its path from there.
        fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
            let mut out = Vec::new();
            let mut todo = vec![dir.to_path_buf()];
            while let Some(d) = todo.pop() {
                for e in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()) {
                    let p = e.path();
                    if p.is_dir() {
                        todo.push(p);
                    } else {
                        let name = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                        out.push((name, std::fs::read(&p).unwrap()));
                    }
                }
            }
            out.sort();
            out
        }

        /// Two clips, the second longer than one locked piece (64 KiB).
        fn droplet() -> Fake {
            let mut f = Fake::new();
            f.record(50, 3000.0);
            f.unix += 100;
            f.record(1500, 3000.0);
            assert!(f.clips[1].1.len() > 64 * 1024);
            f
        }

        #[test]
        fn a_clip_from_an_earlier_power_cycle_is_dated_the_same_way() {
            let tmp = tempfile::tempdir().unwrap();
            let (lib, _key) = library(tmp.path());
            earlier_power_cycle(&lib.root);
        }

        #[test]
        fn every_copy_of_a_clip_is_locked_and_holds_what_a_plain_library_holds() {
            let tmp = tempfile::tempdir().unwrap();
            let plain = tmp.path().join("plain");
            let (s, _) = run(&mut droplet(), &plain, true);
            assert_eq!((s.imported, s.deleted), (2, 2), "{:?}", s.errors);

            let (lib, _key) = library(tmp.path());
            let mut f = droplet();
            let (s, queued) = run(&mut f, &lib.root, true);
            assert_eq!((s.imported, s.deleted, s.kept), (2, 2, 0), "{:?}", s.errors);
            assert!(s.errors.is_empty() && f.clips.is_empty());
            assert_eq!(queued.len(), 2);

            // on the disk: the same files by name, every one a locked file
            let (want, have) = (files(&droplet_dir(&plain)), files(&droplet_dir(&lib.root)));
            assert_eq!(
                have.iter().map(|f| &f.0).collect::<Vec<_>>(),
                want.iter().map(|f| &f.0).collect::<Vec<_>>()
            );
            assert_eq!(
                have.len(),
                7,
                "a ledger, and a FLAC, a note and the raw bytes per clip"
            );
            for ((name, bytes), (_, plain)) in have.iter().zip(&want) {
                assert!(vault::is_sealed(bytes), "{name} is not locked");
                // through the key: byte for byte what a plain library holds
                let read = library::read(&droplet_dir(&lib.root).join(name)).unwrap();
                assert_eq!(&read, plain, "{name}");
            }
            // and the recording decodes from its locked file
            for q in &queued {
                let note = ClipNote::read(q).unwrap();
                assert_eq!(
                    library::decode(q).unwrap().frames() as u32 / 16,
                    note.duration_ms - 80
                );
            }
            // the ledger is read through the key too: nothing left to do
            let mut again = droplet();
            let (s, q) = run(&mut again, &lib.root, false);
            assert_eq!((s.imported, q.len()), (0, 0), "{:?}", s.errors);
            let listed: Vec<ClipInfo> = again.clips.iter().map(|c| c.0.clone()).collect();
            assert_eq!(
                held(&mut again, &lib.root, Some("AB12"), &listed),
                [true, true]
            );
        }

        /// A synced clip, once imported, has the Droplet's own bytes in its
        /// memory's folder, where "Show files" opens, and nowhere else: in a
        /// plain library and, locked, in a protected one. The Droplet still
        /// holds the clips here, and Lake still knows it has them.
        #[test]
        fn an_imported_clips_own_bytes_are_in_its_memorys_folder_alone() {
            use lake_core::clip_note::ORIGINAL_FILE;
            for protected in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let lib = if protected {
                    library(tmp.path()).0
                } else {
                    Library::open_or_create(tmp.path().join("Lake")).unwrap()
                };
                let index = lake_core::Index::open(&lib).unwrap();
                let mut f = droplet();
                let on_device: Vec<Vec<u8>> = f.clips.iter().map(|c| c.1.clone()).collect();
                let (s, queued) = run(&mut f, &lib.root, false);
                assert_eq!((s.imported, s.kept), (2, 2), "{:?}", s.errors);
                let raw = clip_dir(&lib.root, Some("AB12")).join("raw");
                assert_eq!(files(&raw).len(), 2);
                for (flac, device) in queued.iter().zip(&on_device) {
                    let made =
                        lake_core::pipeline::ingest(&lib, &index, flac, &mut |_| {}).unwrap();
                    let original = made.dir.join(ORIGINAL_FILE);
                    assert!(library::read(&original).unwrap() == *device);
                    assert_eq!(
                        vault::is_sealed(&std::fs::read(&original).unwrap()),
                        protected
                    );
                }
                assert_eq!(files(&raw).len(), 0, "the bytes are stored once");
                // the clips are still Lake's: none is copied a second time
                let listed: Vec<ClipInfo> = f.clips.iter().map(|c| c.0.clone()).collect();
                assert_eq!(held(&mut f, &lib.root, Some("AB12"), &listed), [true, true]);
                let (s, queued) = run(&mut f, &lib.root, true);
                assert_eq!((s.imported, queued.len()), (0, 0), "{:?}", s.errors);
                assert_eq!(files(&raw).len(), 0);
            }
        }

        /// A clip Lake holds by a ledger line from before clips were told
        /// apart by their stamp is found by its bytes under `raw/`: the
        /// import leaves those where they are, so the clip is not copied
        /// again from a Droplet that still has it.
        #[test]
        fn a_clip_held_by_an_old_ledger_line_is_still_held_once_imported() {
            use lake_core::clip_note::{keep_original, ORIGINAL_FILE};
            let tmp = tempfile::tempdir().unwrap();
            let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
            let index = lake_core::Index::open(&lib).unwrap();
            let mut f = Fake::new();
            let c = f.record(50, 3000.0);
            let (s, queued) = run(&mut f, &lib.root, false);
            assert_eq!((s.imported, s.kept), (1, 1), "{:?}", s.errors);
            // as an older Lake left it: the line and the bytes named by the
            // clip's time and number, and a note that says so
            let dir = clip_dir(&lib.root, Some("AB12"));
            let old = dir.join("raw").join(format!("{}_{}.drp", c.start, c.id));
            let mut note = ClipNote::read(&queued[0]).unwrap();
            std::fs::rename(dir.join(&note.raw), &old).unwrap();
            note.raw = format!("raw/{}_{}.drp", c.start, c.id);
            std::fs::write(
                ClipNote::path_for(&queued[0]),
                serde_json::to_vec(&note).unwrap(),
            )
            .unwrap();
            std::fs::write(dir.join("synced.txt"), format!("{} {}\n", c.start, c.id)).unwrap();

            let made = lake_core::pipeline::ingest(&lib, &index, &queued[0], &mut |_| {}).unwrap();
            assert!(old.is_file() && !made.dir.join(ORIGINAL_FILE).exists());
            let m = Library::read_memory(&made.dir).unwrap();
            assert!(!keep_original(&made.dir, &m).unwrap());
            assert!(old.is_file());
            assert_eq!(
                held(&mut f, &lib.root, Some("AB12"), std::slice::from_ref(&c)),
                [true]
            );
            let (s, queued) = run(&mut f, &lib.root, true);
            assert_eq!((s.imported, queued.len()), (0, 0), "{:?}", s.errors);
        }

        #[test]
        fn while_the_library_is_locked_no_clip_is_copied_and_none_leaves_the_droplet() {
            let tmp = tempfile::tempdir().unwrap();
            let (lib, key) = library(tmp.path());
            let mut f = Fake::new();
            f.record(50, 3000.0);
            let (s, _) = run(&mut f, &lib.root, true);
            assert_eq!((s.imported, s.deleted), (1, 1), "{:?}", s.errors);
            let before = files(&droplet_dir(&lib.root));

            lib.lock();
            f.unix += 100;
            f.record(60, 3000.0);
            let (s, queued) = run(&mut f, &lib.root, true);
            assert_eq!((s.imported, s.deleted, s.kept), (0, 0, 0));
            assert_eq!(s.errors.len(), 1, "{:?}", s.errors);
            assert!(queued.is_empty());
            assert_eq!(f.clips.len(), 1, "the clip is still on the Droplet");
            assert_eq!(
                files(&droplet_dir(&lib.root)),
                before,
                "nothing was written"
            );

            lib.unlock(key).unwrap();
            let (s, queued) = run(&mut f, &lib.root, true);
            assert_eq!((s.imported, s.deleted), (1, 1), "{:?}", s.errors);
            assert_eq!(queued.len(), 1);
            assert!(f.clips.is_empty());
            for (name, bytes) in files(&droplet_dir(&lib.root)) {
                assert!(vault::is_sealed(&bytes), "{name} is not locked");
            }
        }

        /// A copy made before the library was protected is found again
        /// after: by the new ledger line, and by a line from before clips
        /// were told apart by their stamp, which counts only with its raw copy.
        #[test]
        fn clips_copied_before_the_library_was_protected_are_still_held() {
            let tmp = tempfile::tempdir().unwrap();
            let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
            let mut f = Fake::new();
            f.record(50, 3000.0);
            let (s, _) = run(&mut f, &lib.root, false);
            assert_eq!((s.imported, s.kept), (1, 1), "{:?}", s.errors);
            f.unix += 100;
            let old = f.record(60, 3000.0);
            let dir = clip_dir(&lib.root, Some("AB12"));
            append_line(
                &dir.join("synced.txt"),
                &format!("{} {}", old.start, old.id),
            )
            .unwrap();
            std::fs::write(
                dir.join("raw")
                    .join(format!("{}_{}.drp", old.start, old.id)),
                &f.clips[1].1,
            )
            .unwrap();

            let key = Key::generate();
            switch::turn_on_from(&lib, &key, Vault::new(&key), None, &mut |_| true).unwrap();
            for (name, bytes) in files(&droplet_dir(&lib.root)) {
                assert!(vault::is_sealed(&bytes), "{name} is not locked");
            }
            let listed: Vec<ClipInfo> = f.clips.iter().map(|c| c.0.clone()).collect();
            assert_eq!(held(&mut f, &lib.root, Some("AB12"), &listed), [true, true]);
            let (s, q) = run(&mut f, &lib.root, true);
            assert_eq!(
                (s.imported, s.deleted, q.len()),
                (0, 0, 0),
                "{:?}",
                s.errors
            );
        }
    }
}
