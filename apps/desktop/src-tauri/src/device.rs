//! The Droplet tab: status and the button gesture map of a Droplet on USB.
//! USB calls block (up to 5 s), so they run off the main thread. One
//! connection is kept and dropped on any error; the next call reconnects.
//!
//! Every Droplet has a unique USB serial number (the nRF5340's factory
//! DEVICEID), so its clips go to `<library>/droplet/<serial>/`. A watcher
//! syncs new clips when a Droplet is plugged in (`[droplet] auto_sync`).
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lake_device::{
    Client, ClipInfo, ClipMeta, DeviceError, DeviceStatus, GestureMap, Hello, Rule, UsbTransport,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::clip_sync::{append_line, droplet_dir, held, read_lines, sync_clips, ClipSource};
use crate::AppState;

/// One open connection and what was learnt over it.
struct Conn {
    client: Client<UsbTransport>,
    /// Clip stamps by (id, start, bytes): they do not change while the
    /// Droplet stays up, and a restart ends the connection.
    stamps: HashMap<(u32, u32, u32), Option<ClipMeta>>,
}

#[derive(Default, Clone)]
pub struct DeviceSlot(Arc<Mutex<Option<Conn>>>);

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
    with_conn(slot, |c| f(&mut c.client))
}

fn with_conn<T>(
    slot: &DeviceSlot,
    f: impl FnOnce(&mut Conn) -> Result<T, DeviceError>,
) -> Result<T, DeviceError> {
    // a panic in another call must not take the Droplet tab down with it
    let mut guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(Conn {
            client: lake_device::connect()?,
            stamps: HashMap::new(),
        });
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
        let serial = Client::serial(c);
        let hello = c.hello()?;
        let status = Client::status(c)?;
        let g = match c.gestures() {
            Ok(m) => Ok(m),
            Err(e @ (DeviceError::Unsupported | DeviceError::Map(_))) => Err(e.to_string()),
            Err(e) => return Err(e),
        };
        let clips = Client::clips(c).unwrap_or_default();
        Ok((serial, hello, status, g, clips))
    });
    match r {
        Ok((serial, hello, status, g, clips)) => DeviceState {
            clips: {
                let done = held(&mut Usb(slot), root, serial.as_deref(), &clips);
                clips
                    .into_iter()
                    .zip(done)
                    .map(|(clip, synced)| ClipRow { synced, clip })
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

/// Whether a Droplet is plugged in. Reads the USB bus only: nothing is opened
/// or claimed, so other programs keep the interface. Changes arrive as
/// `lake://device-present` (see [`watch`]).
#[tauri::command]
pub async fn device_present() -> bool {
    tauri::async_runtime::spawn_blocking(|| lake_device::present().is_ok_and(|d| !d.is_empty()))
        .await
        .unwrap_or(false)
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
pub struct SyncState {
    running: Arc<AtomicBool>,
    /// The last sync could not reach the Droplet (the watcher tries again).
    unreached: Arc<AtomicBool>,
}

impl SyncState {
    /// A sync is copying clips from the Droplet right now.
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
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
        /// Copied but left on the device (deleting was off, or the copy was not whole).
        kept: usize,
        errors: Vec<String>,
    },
}

/// The Droplet on USB as the sync sees it. Clip stamps are remembered for as
/// long as the connection lives (a restart of the Droplet ends it).
struct Usb<'a>(&'a DeviceSlot);

impl Usb<'_> {
    fn call<T>(
        &mut self,
        f: impl FnOnce(&mut Client<UsbTransport>) -> Result<T, DeviceError>,
    ) -> Result<T, String> {
        with_client(self.0, f).map_err(|e| e.to_string())
    }
}

impl ClipSource for Usb<'_> {
    fn serial(&mut self) -> Result<Option<String>, String> {
        self.call(|c| Ok(Client::serial(c)))
    }
    fn status(&mut self) -> Result<DeviceStatus, String> {
        self.call(Client::status)
    }
    fn clips(&mut self) -> Result<Vec<ClipInfo>, String> {
        self.call(Client::clips)
    }
    fn stamp(&mut self, c: &ClipInfo) -> Result<Option<ClipMeta>, String> {
        let key = (c.id, c.start, c.bytes);
        with_conn(self.0, |conn| {
            if let Some(s) = conn.stamps.get(&key) {
                return Ok(s.clone());
            }
            let s = conn.client.clip_stamp(c)?;
            conn.stamps.insert(key, s.clone());
            Ok(s)
        })
        .map_err(|e| e.to_string())
    }
    fn read(&mut self, c: &ClipInfo, progress: &mut dyn FnMut(u32)) -> Result<Vec<u8>, String> {
        self.call(|cl| cl.read_clip(c, progress))
    }
    fn delete(&mut self, c: &ClipInfo) -> Result<(), String> {
        let key = (c.id, c.start, c.bytes);
        with_conn(self.0, |conn| {
            conn.stamps.remove(&key);
            conn.client.delete_clip(c)
        })
        .map_err(|e| e.to_string())
    }
    fn set_time(&mut self, unix_s: u32) -> Result<(), String> {
        self.call(|c| Client::set_time(c, unix_s))
    }
}

fn now_unix() -> u32 {
    jiff::Timestamp::now().as_second().clamp(0, u32::MAX as i64) as u32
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
/// `known` holds the original paths of the sources already in the library.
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
                !done.contains(n) && !known.contains(&*p.to_string_lossy())
            })
            .collect();
        v.sort();
        out.extend(v);
    }
    out
}

fn run_sync(
    app: &AppHandle,
    slot: &DeviceSlot,
    delete: bool,
    root: &Path,
    mut queue: impl FnMut(PathBuf) -> Result<(), String>,
) -> bool {
    let mut progress = |index: usize, total: usize, bytes: u32, clip_bytes: u32| {
        let _ = app.emit(
            "lake://device-sync",
            &SyncEvent::Running {
                index,
                total,
                bytes,
                clip_bytes,
            },
        );
    };
    let sum = sync_clips(
        &mut Usb(slot),
        root,
        delete,
        now_unix(),
        &mut progress,
        &mut queue,
    );
    tracing::info!(
        "droplet sync: reached {}, imported {}, deleted {}, kept {}, {} error(s)",
        sum.reached,
        sum.imported,
        sum.deleted,
        sum.kept,
        sum.errors.len()
    );
    for e in &sum.errors {
        tracing::warn!("droplet sync: {e}");
    }
    let _ = app.emit(
        "lake://device-sync",
        &SyncEvent::Done {
            imported: sum.imported,
            deleted: sum.deleted,
            kept: sum.kept,
            errors: sum.errors,
        },
    );
    sum.reached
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

/// Adds a device event to the library's log (docs/EVENTS.md). A log that
/// cannot be written never stops a sync.
fn log_event(app: &AppHandle, kind: &str, data: serde_json::Value) {
    let state = app.state::<AppState>();
    let logged = state.index.lock().map_err(|e| e.to_string()).and_then(|i| {
        i.emit(kind, None, lake_core::events::BY_LAKE, data)
            .map_err(|e| e.to_string())?;
        Ok(lake_core::rules::settle(&state.lib, &i))
    });
    match logged {
        Ok(true) => drop(app.emit("lake://memory-updated", "")),
        Ok(false) => {}
        Err(e) => tracing::warn!("event log: {kind}: {e}"),
    }
}

/// Runs a sync on a thread unless one is running: asking again while it
/// runs (a second click, a click during the sync that plugging in started)
/// joins it, and its `lake://device-sync` events tell both. With `release`,
/// the USB connection is dropped afterwards so other tools can claim the
/// Droplet.
fn start_sync(app: &AppHandle, delete: bool, release: bool) -> Result<(), String> {
    let sync = app.state::<SyncState>().inner().clone();
    if sync.running.swap(true, Ordering::SeqCst) {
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
            log_event(
                &a2,
                lake_core::events::CLIP_SYNCED,
                serde_json::json!({ "file": p.file_name().map(|n| n.to_string_lossy()) }),
            );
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
        let reached = run_sync(&app, &slot, delete, &root, queue);
        sync.unreached.store(!reached, Ordering::SeqCst);
        if release {
            if let Ok(mut g) = slot.0.lock() {
                *g = None;
            }
        }
        sync.running.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// Watches USB for a Droplet being plugged in (or waking up) and syncs its
/// new clips when `[droplet] auto_sync` is on. Listing devices does not open
/// them, so polling is cheap and leaves the Droplet free for other tools.
/// A sync that could not reach the Droplet (still starting up, or held by
/// another program for a moment) is tried again a few times.
pub fn watch(app: AppHandle) {
    const RETRIES: u32 = 5;
    std::thread::spawn(move || {
        let mut seen: HashSet<String> = HashSet::new();
        let mut retries = 0;
        loop {
            if let Ok(now) = lake_device::present() {
                let now: HashSet<String> = now.into_iter().collect();
                // the sidebar shows this beside the Droplet tab
                if now.is_empty() != seen.is_empty() {
                    let _ = app.emit("lake://device-present", !now.is_empty());
                }
                let arrived = now.iter().any(|s| !seen.contains(s));
                let sync = app.state::<SyncState>().inner().clone();
                if arrived {
                    let mut serials: Vec<&String> = now.difference(&seen).collect();
                    serials.sort();
                    log_event(
                        &app,
                        lake_core::events::DROPLET_CONNECTED,
                        serde_json::json!({ "serials": serials }),
                    );
                    retries = RETRIES;
                    sync.unreached.store(false, Ordering::SeqCst);
                }
                let again = !now.is_empty()
                    && retries > 0
                    && !sync.running.load(Ordering::SeqCst)
                    && sync.unreached.swap(false, Ordering::SeqCst);
                if now.is_empty() {
                    retries = 0;
                }
                seen = now;
                if arrived || again {
                    let cfg = app.state::<AppState>().lib.config().unwrap_or_default();
                    if !cfg.droplet.auto_sync {
                        tracing::info!("droplet sync: a Droplet is on USB, auto_sync is off");
                    }
                    if cfg.droplet.auto_sync {
                        // let the host finish setting the device up first
                        std::thread::sleep(Duration::from_millis(1500));
                        retries = retries.saturating_sub(1);
                        tracing::info!(
                            "droplet sync: starting (delete after sync: {})",
                            cfg.droplet.delete_after_sync
                        );
                        if let Err(e) = start_sync(&app, cfg.droplet.delete_after_sync, true) {
                            tracing::warn!("droplet sync: not started: {e}");
                        }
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
    use crate::clip_sync::clip_dir;

    #[test]
    fn copies_not_yet_imported_are_found_once() {
        let tmp = std::env::temp_dir().join(format!("lake-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let legacy = droplet_dir(&tmp);
        let dev = clip_dir(&tmp, Some("AB12"));
        let other = clip_dir(&tmp, Some("CD34"));
        for d in [&legacy, &dev, &other] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("synced.txt"), "1 1\n").unwrap();
        }
        std::fs::write(legacy.join("Droplet a.flac"), b"").unwrap();
        std::fs::write(dev.join("Droplet b.flac"), b"").unwrap();
        std::fs::write(dev.join("Droplet c.flac"), b"").unwrap();
        // the same name from another Droplet is another clip
        std::fs::write(other.join("Droplet c.flac"), b"").unwrap();
        let known: HashSet<String> =
            [dev.join("Droplet c.flac").to_string_lossy().into_owned()].into();
        let names = |v: Vec<PathBuf>| -> Vec<String> {
            let mut n: Vec<String> = v
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        assert_eq!(
            names(unimported_clips(&tmp, &known)),
            ["Droplet a.flac", "Droplet b.flac", "Droplet c.flac"]
        );
        note_imported(&dev.join("Droplet b.flac"));
        note_imported(&other.join("Droplet c.flac"));
        assert_eq!(names(unimported_clips(&tmp, &known)), ["Droplet a.flac"]);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
