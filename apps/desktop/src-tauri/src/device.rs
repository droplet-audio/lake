//! The Droplet tab: status and the button gesture map of a Droplet on USB.
//! USB calls block (up to 5 s), so they run off the main thread. One
//! connection is kept and dropped on any error; the next call reconnects.
//!
//! Every Droplet has a unique USB serial number (the nRF5340's factory
//! DEVICEID), so its clips go to `<library>/droplet/<serial>/`. A watcher
//! syncs new clips when a Droplet is plugged in (`[droplet] auto_sync`).
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lake_device::{
    clips::FLAG_DAMAGED, Client, ClipInfo, DeviceError, DeviceStatus, GestureMap, Hello, Rule,
    UsbTransport,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::AppState;

#[derive(Default, Clone)]
pub struct DeviceSlot(Arc<Mutex<Option<Client<UsbTransport>>>>);

#[derive(Debug, Serialize)]
pub struct ClipRow {
    #[serde(flatten)]
    clip: ClipInfo,
    synced: bool,
}

#[derive(Debug, Serialize)]
pub struct DeviceState {
    connected: bool,
    /// The Droplet's own ID (USB serial number), unique per device.
    serial: Option<String>,
    hello: Option<Hello>,
    status: Option<DeviceStatus>,
    /// None with `gestures_error` set when the firmware has no gesture map yet.
    gestures: Option<GestureMap>,
    gestures_error: Option<String>,
    /// The clips on the device, oldest first; `synced` once Lake has a copy.
    clips: Vec<ClipRow>,
    /// Why the last attempt failed, other than "no Droplet plugged in".
    error: Option<String>,
}

fn with_client<T>(
    slot: &DeviceSlot,
    f: impl FnOnce(&mut Client<UsbTransport>) -> Result<T, DeviceError>,
) -> Result<T, DeviceError> {
    let mut guard = slot.0.lock().unwrap();
    if guard.is_none() {
        *guard = Some(lake_device::connect()?);
    }
    let r = f(guard.as_mut().unwrap());
    if matches!(
        r,
        Err(DeviceError::Usb(_)
            | DeviceError::Timeout
            | DeviceError::Protocol(_)
            | DeviceError::NotConnected)
    ) {
        *guard = None;
    }
    r
}

fn read_state(slot: &DeviceSlot, root: &Path) -> DeviceState {
    let r = with_client(slot, |c| {
        let serial = c.serial();
        let hello = c.hello()?;
        let status = c.status()?;
        let g = match c.gestures() {
            Ok(m) => Ok(m),
            Err(e @ (DeviceError::Unsupported | DeviceError::Map(_))) => Err(e.to_string()),
            Err(e) => return Err(e),
        };
        let clips = c.clips().unwrap_or_default();
        Ok((serial, hello, status, g, clips))
    });
    match r {
        Ok((serial, hello, status, g, clips)) => DeviceState {
            clips: {
                let done = synced_keys(root, &clip_dir(root, serial.as_deref()));
                clips
                    .into_iter()
                    .map(|clip| ClipRow {
                        synced: done.contains(&key(&clip)),
                        clip,
                    })
                    .collect()
            },
            connected: true,
            serial,
            hello: Some(hello),
            status: Some(status),
            gestures_error: g.as_ref().err().cloned(),
            gestures: g.ok(),
            error: None,
        },
        Err(e) => DeviceState {
            connected: false,
            serial: None,
            hello: None,
            status: None,
            gestures: None,
            gestures_error: None,
            clips: Vec::new(),
            error: (!matches!(e, DeviceError::NotConnected)).then(|| e.to_string()),
        },
    }
}

#[tauri::command]
pub async fn device_state(
    slot: State<'_, DeviceSlot>,
    state: State<'_, AppState>,
) -> Result<DeviceState, String> {
    let slot = slot.inner().clone();
    let root = state.lib.root.clone();
    tauri::async_runtime::spawn_blocking(move || read_state(&slot, &root))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn device_set_gestures(
    slot: State<'_, DeviceSlot>,
    power_off_tenths: u8,
    rules: Vec<Rule>,
) -> Result<GestureMap, String> {
    let slot = slot.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        with_client(&slot, |c| c.set_gestures(power_off_tenths, &rules))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn device_set_preroll(slot: State<'_, DeviceSlot>, seconds: u16) -> Result<(), String> {
    let slot = slot.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        with_client(&slot, |c| c.set_preroll_seconds(seconds))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Drops the connection so other programs can claim the interface.
#[tauri::command]
pub fn device_release(slot: State<'_, DeviceSlot>) {
    // try_lock: a call in flight finishes and keeps it; the next release frees it
    if let Ok(mut g) = slot.0.try_lock() {
        *g = None;
    }
}

// ---------------------------------------------------------------- sync

#[derive(Default, Clone)]
pub struct SyncState(Arc<AtomicBool>);

impl SyncState {
    /// A sync is copying clips from the Droplet right now.
    pub fn running(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// `lake://device-sync`: progress while a sync runs, then a summary.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SyncEvent {
    Running {
        /// 1-based clip being copied, of `total`.
        index: usize,
        total: usize,
        bytes: u32,
        clip_bytes: u32,
    },
    Done {
        imported: usize,
        deleted: usize,
        /// Copied but left on the device (deleting was off, or the copy looked short).
        kept: usize,
        errors: Vec<String>,
    },
}

fn droplet_dir(root: &Path) -> PathBuf {
    root.join("droplet")
}

/// `<library>/droplet/<serial>/`: one folder per Droplet.
fn clip_dir(root: &Path, serial: Option<&str>) -> PathBuf {
    let s: String = serial
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    droplet_dir(root).join(if s.is_empty() { "unknown".into() } else { s })
}

fn read_lines(path: &Path) -> HashSet<String> {
    std::fs::read_to_string(path)
        .map(|t| {
            t.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| writeln!(f, "{line}"))
}

/// After a clip's FLAC is in the library: noted in `imported.txt` beside it,
/// so a copy that never got imported (Lake quit first) is picked up at start.
pub fn note_imported(flac: &Path) {
    let (Some(dir), Some(name)) = (flac.parent(), flac.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    if dir.join("synced.txt").is_file() {
        let _ = append_line(&dir.join("imported.txt"), name);
    }
}

/// Clip FLACs copied from a Droplet but not imported yet, oldest first.
/// `known` holds the file names of sources already in the library.
pub fn unimported_clips(root: &Path, known: &HashSet<String>) -> Vec<PathBuf> {
    let base = droplet_dir(root);
    let mut dirs = vec![base.clone()];
    if let Ok(rd) = std::fs::read_dir(&base) {
        dirs.extend(
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir()),
        );
    }
    let mut out = Vec::new();
    for d in dirs {
        if !d.join("synced.txt").is_file() {
            continue;
        }
        let done = read_lines(&d.join("imported.txt"));
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut v: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "flac"))
            .filter(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                !done.contains(n) && !known.contains(n)
            })
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

fn key(c: &ClipInfo) -> String {
    format!("{} {}", c.start, c.id)
}

/// Clips already copied, from `synced.txt` ("start id" lines) in the
/// Droplet's folder, plus `<library>/droplet/synced.txt` from before clips
/// were kept per Droplet.
fn synced_keys(root: &Path, dir: &Path) -> HashSet<String> {
    let mut k = read_lines(&dir.join("synced.txt"));
    k.extend(read_lines(&droplet_dir(root).join("synced.txt")));
    k
}

fn clip_name(c: &ClipInfo) -> String {
    if c.start < 1_000_000_000 {
        return format!("Droplet clip {}", c.id);
    }
    let t = jiff::Timestamp::from_second(c.start as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H.%M.%S")
                .to_string()
        })
        .unwrap_or_else(|_| c.start.to_string());
    format!("Droplet {}{t}", if c.time_approx { "~" } else { "" })
}

/// One clip: copy it, keep the raw stream, write the stereo FLAC and check it
/// reads back. Returns the FLAC and whether the copy is whole (safe to delete).
fn copy_clip(
    slot: &DeviceSlot,
    dir: &Path,
    c: &ClipInfo,
    on_bytes: &mut dyn FnMut(u32),
) -> Result<(PathBuf, bool), String> {
    let data =
        with_client(slot, |cl| cl.read_clip(c, &mut *on_bytes)).map_err(|e| e.to_string())?;
    let name = clip_name(c);
    let raw_dir = dir.join("raw");
    std::fs::create_dir_all(&raw_dir).map_err(|e| e.to_string())?;
    // the device's own bytes, kept so the clip can be converted again later
    std::fs::write(raw_dir.join(format!("{}_{}.drp", c.start, c.id)), &data)
        .map_err(|e| e.to_string())?;
    let audio = lake_device::split_records(&data);
    if audio.left.is_empty() {
        return Err(format!("{name}: no audio in the clip"));
    }
    let flac = dir.join(format!("{name}.flac"));
    lake_audio::droplet::write_clip(&flac, &audio.left, &audio.right)
        .map_err(|e| format!("{name}: {e:#}"))?;
    let whole = audio.used == data.len() && c.flags & FLAG_DAMAGED == 0;
    Ok((flac, whole))
}

fn run_sync(
    app: &AppHandle,
    slot: &DeviceSlot,
    delete: bool,
    root: &Path,
    queue: impl Fn(PathBuf) -> Result<(), String>,
) {
    let mut errors = Vec::new();
    let (mut imported, mut deleted, mut kept) = (0, 0, 0);
    let mut dir = clip_dir(root, None);
    let todo: Vec<ClipInfo> = match with_client(slot, |c| Ok((c.serial(), c.clips()?))) {
        Ok((serial, list)) => {
            dir = clip_dir(root, serial.as_deref());
            let done = synced_keys(root, &dir);
            list.into_iter()
                .filter(|c| !c.open && !done.contains(&key(c)))
                .collect()
        }
        Err(e) => {
            errors.push(e.to_string());
            Vec::new()
        }
    };
    let total = todo.len();
    for (i, c) in todo.iter().enumerate() {
        let emit = |bytes: u32| {
            let _ = app.emit(
                "lake://device-sync",
                &SyncEvent::Running {
                    index: i + 1,
                    total,
                    bytes,
                    clip_bytes: c.bytes,
                },
            );
        };
        emit(0);
        let mut last = 0u32;
        let mut on = |n: u32| {
            if n - last >= 256 * 1024 || n == c.bytes {
                last = n;
                emit(n);
            }
        };
        let (flac, whole) = match std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|_| copy_clip(slot, &dir, c, &mut on))
        {
            Ok(r) => r,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        if let Err(e) = queue(flac) {
            errors.push(e);
            continue;
        }
        imported += 1;
        if let Err(e) = append_line(&dir.join("synced.txt"), &key(c)) {
            errors.push(format!("synced.txt: {e}"));
            kept += 1;
            continue;
        }
        if delete && whole {
            match with_client(slot, |cl| cl.delete_clip(c)) {
                Ok(()) => deleted += 1,
                Err(e) => {
                    errors.push(format!(
                        "{}: copied, but not deleted from the Droplet: {e}",
                        clip_name(c)
                    ));
                    kept += 1;
                }
            }
        } else {
            kept += 1;
        }
    }
    let _ = app.emit(
        "lake://device-sync",
        &SyncEvent::Done {
            imported,
            deleted,
            kept,
            errors,
        },
    );
}

/// Copies every finished clip Lake does not have yet into
/// `<library>/droplet/<serial>/` (a stereo FLAC, plus the raw stream under
/// `raw/`), imports it, and with `delete` removes it from the Droplet once the
/// FLAC has been read back whole. Returns at once; progress comes as
/// `lake://device-sync` events.
#[tauri::command]
pub fn device_sync(app: AppHandle, delete: bool) -> Result<(), String> {
    start_sync(&app, delete, false)
}

/// Runs a sync on a thread unless one is running: asking again while it
/// runs (a second click, a click during the sync that plugging in started)
/// joins it, and its `lake://device-sync` events tell both. With `release`,
/// the USB connection is dropped afterwards so other tools can claim the
/// Droplet.
fn start_sync(app: &AppHandle, delete: bool, release: bool) -> Result<(), String> {
    let sync = app.state::<SyncState>().inner().clone();
    if sync.0.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let slot = app.state::<DeviceSlot>().inner().clone();
    let state = app.state::<AppState>();
    let root = state.lib.root.clone();
    let (jobs, queued, status) = (
        state.jobs.clone(),
        state.queued.clone(),
        state.status.clone(),
    );
    let app = app.clone();
    std::thread::spawn(move || {
        let a2 = app.clone();
        let queue = move |p: PathBuf| {
            crate::queue_imports(
                &a2,
                &jobs,
                &queued,
                &status,
                vec![p],
                crate::Job::ImportClip,
            )
            .map_err(|e| e.to_string())
        };
        run_sync(&app, &slot, delete, &root, queue);
        if release {
            if let Ok(mut g) = slot.0.lock() {
                *g = None;
            }
        }
        sync.0.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// Watches USB for a Droplet being plugged in (or waking up) and syncs its
/// new clips when `[droplet] auto_sync` is on. Listing devices does not open
/// them, so polling is cheap and leaves the Droplet free for other tools.
pub fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        let mut seen: HashSet<String> = HashSet::new();
        loop {
            if let Ok(now) = lake_device::present() {
                let now: HashSet<String> = now.into_iter().collect();
                let arrived = now.iter().any(|s| !seen.contains(s));
                seen = now;
                if arrived {
                    let cfg = app.state::<AppState>().lib.config().unwrap_or_default();
                    if cfg.droplet.auto_sync {
                        // let the host finish setting the device up first
                        std::thread::sleep(Duration::from_millis(1500));
                        let _ = start_sync(&app, cfg.droplet.delete_after_sync, true);
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn copies_not_yet_imported_are_found_once() {
        let tmp = std::env::temp_dir().join(format!("lake-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let legacy = droplet_dir(&tmp);
        let dev = clip_dir(&tmp, Some("AB12"));
        for d in [&legacy, &dev] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("synced.txt"), "1 1\n").unwrap();
        }
        std::fs::write(legacy.join("Droplet a.flac"), b"").unwrap();
        std::fs::write(dev.join("Droplet b.flac"), b"").unwrap();
        std::fs::write(dev.join("Droplet c.flac"), b"").unwrap();
        let known: HashSet<String> = ["Droplet c.flac".to_string()].into();
        let names = |v: Vec<PathBuf>| -> Vec<String> {
            v.iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            names(unimported_clips(&tmp, &known)),
            ["Droplet a.flac", "Droplet b.flac"]
        );
        note_imported(&dev.join("Droplet b.flac"));
        assert_eq!(names(unimported_clips(&tmp, &known)), ["Droplet a.flac"]);
        // the legacy synced.txt still counts for any Droplet
        assert!(synced_keys(&tmp, &clip_dir(&tmp, Some("CD34"))).contains("1 1"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
