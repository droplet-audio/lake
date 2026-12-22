//! Keeping a clip that arrived from a Droplet: the device's own bytes under
//! `raw/`, the two microphones as one FLAC, the clip's note and a line in the
//! ledger, in `<library>/droplet/<serial>/`.
//!
//! This is the copy step of the desktop's `clip_sync.rs`, with the same file
//! names, the same note and the same ledger lines, so a library made on a
//! phone reads on a computer as if Lake had synced the clips itself. It never
//! asks the Droplet to delete anything: whether a phone's copy may is not
//! decided. The two copies of this logic should become one when the phone
//! app is more than a demo.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use lake_core::clip_note::ClipNote;
use lake_core::library::sha256_bytes;
use lake_device::clips::{ClipInfo, ClipMeta, FLAG_DAMAGED};

/// `<library>/droplet/<serial>/`: one folder per Droplet.
pub fn clip_dir(root: &Path, serial: Option<&str>) -> PathBuf {
    let s: String = serial
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    root.join("droplet")
        .join(if s.is_empty() { "unknown".into() } else { s })
}

/// A ledger line: the clip's address on the device, its size and its stamp.
pub fn ledger_key(start: u32, id: u32, bytes: u32, stamp: Option<(u32, u64)>) -> String {
    match stamp {
        Some((boot_id, boot_ms)) => format!("v2 {start} {id} {bytes} {boot_id} {boot_ms}"),
        None => format!("v2 {start} {id} {bytes} - -"),
    }
}

/// The ledger of a Droplet's folder, one clip per line.
pub fn ledger(dir: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(dir.join("synced.txt"))
        .map(|t| {
            t.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")?;
    f.sync_all()?;
    if let Some(dir) = path.parent() {
        lake_audio::droplet::sync_dir(dir)?;
    }
    Ok(())
}

/// When the clip started and whether that is a guess (see the desktop's
/// `clip_sync::clip_start`): a clip stamped before the clock was set is placed
/// by the device's boot clock if the device has not restarted since.
pub fn clip_start(
    c: &ClipInfo,
    stamp: Option<&ClipMeta>,
    device_boot: Option<(u32, u64)>,
    now_unix: u32,
) -> (u32, bool) {
    if !c.time_approx {
        return (c.start, false);
    }
    if let (Some(m), Some((boot_id, boot_ms))) = (stamp, device_boot) {
        if boot_id == m.boot_id && boot_ms >= m.boot_ms {
            let ago = ((boot_ms - m.boot_ms) / 1000).min(now_unix as u64) as u32;
            return (now_unix - ago, false);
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

/// Writes `data` through a temporary file, flushed to the disk, then reads it
/// back and checks it is what was written.
fn write_durable(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        lake_audio::droplet::sync_dir(dir)?;
    }
    if std::fs::read(path)? != data {
        bail!(
            "{}: what the disk holds differs from what was written",
            path.display()
        );
    }
    Ok(())
}

/// Stores the device's bytes under `raw/`. A file of that name with other
/// content is left alone and the clip gets a name of its own.
fn store_raw(raw_dir: &Path, stem: &str, data: &[u8], sha: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(raw_dir)?;
    for name in [format!("{stem}.drp"), format!("{stem}_{}.drp", &sha[..12])] {
        let p = raw_dir.join(&name);
        match std::fs::read(&p) {
            Ok(have) if have == data => return Ok(p),
            Ok(_) => continue,
            Err(_) => {
                write_durable(&p, data).with_context(|| p.display().to_string())?;
                return Ok(p);
            }
        }
    }
    bail!("{stem}: a different clip is stored under both of its names")
}

/// The FLAC path for a clip: its name, or "name (2)"... if that is another
/// clip's. A file whose note names this clip's bytes is this clip from an
/// earlier, unfinished copy, and is written again in place.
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

pub struct Stored {
    pub flac: PathBuf,
    pub raw: PathBuf,
    pub raw_sha256: String,
    /// Every byte parsed and the device did not flag the clip as damaged.
    pub whole: bool,
}

/// Keeps `data`, the whole clip as the Droplet sent it.
pub fn store_clip(
    root: &Path,
    serial: Option<&str>,
    c: &ClipInfo,
    device_boot: Option<(u32, u64)>,
    now_unix: u32,
    data: &[u8],
) -> Result<Stored> {
    let audio = lake_device::split_records(data);
    let stamp = audio.meta.as_ref();
    let (start, estimated) = clip_start(c, stamp, device_boot, now_unix);
    let name = clip_name(start, estimated, c.id);
    if data.len() != c.bytes as usize {
        bail!("{name}: got {} of {} bytes", data.len(), c.bytes);
    }
    let dir = clip_dir(root, serial);
    let sha = sha256_bytes(data);
    // the device's own bytes first: whatever happens next, the clip is safe
    let stem = match stamp {
        Some(m) => format!("{}_{}_{}_{}", c.start, c.id, m.boot_id, m.boot_ms),
        None => format!("{}_{}_{}", c.start, c.id, &sha[..12]),
    };
    let raw = store_raw(&dir.join("raw"), &stem, data, &sha)?;
    if audio.left.is_empty() {
        bail!("{name}: no audio in the clip (its bytes are kept in raw/)");
    }
    let flac = free_flac(&dir, &name, &sha);
    lake_audio::droplet::write_clip(&flac, &audio.left, &audio.right)
        .with_context(|| name.clone())?;
    let note = ClipNote {
        serial: serial.map(str::to_string),
        clip_id: c.id,
        start_unix: start,
        start_estimated: estimated,
        duration_ms: (audio.left.len() as u32).saturating_mul(20),
        press_ms: stamp.and_then(|m| m.press_ms),
        boot_id: stamp.map(|m| m.boot_id),
        boot_ms: stamp.map(|m| m.boot_ms),
        raw: format!(
            "raw/{}",
            raw.file_name().and_then(|n| n.to_str()).unwrap_or_default()
        ),
        raw_sha256: sha.clone(),
    };
    write_durable(
        &ClipNote::path_for(&flac),
        &serde_json::to_vec_pretty(&note)?,
    )?;
    let key = ledger_key(
        c.start,
        c.id,
        c.bytes,
        stamp.map(|m| (m.boot_id, m.boot_ms)),
    );
    if !ledger(&dir).contains(&key) {
        append_line(&dir.join("synced.txt"), &key)
            .map_err(|e| anyhow!("{name}: copied, but not noted in synced.txt: {e}"))?;
    }
    Ok(Stored {
        flac,
        raw,
        raw_sha256: sha,
        whole: audio.used == data.len() && c.flags & FLAG_DAMAGED == 0,
    })
}
