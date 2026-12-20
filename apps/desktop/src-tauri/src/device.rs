//! The Droplet tab: status and the button gesture map of a Droplet on USB.
//! USB calls block (up to 5 s), so they run off the main thread. One
//! connection is kept and dropped on any error; the next call reconnects.
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lake_device::{
    clips::FLAG_DAMAGED, Client, ClipInfo, DeviceError, DeviceStatus, GestureMap, Hello, Rule,
    UsbTransport,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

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

fn read_state(slot: &DeviceSlot, droplet_dir: &Path) -> DeviceState {
    let r = with_client(slot, |c| {
        let hello = c.hello()?;
        let status = c.status()?;
        let g = match c.gestures() {
            Ok(m) => Ok(m),
            Err(e @ (DeviceError::Unsupported | DeviceError::Map(_))) => Err(e.to_string()),
            Err(e) => return Err(e),
        };
        let clips = c.clips().unwrap_or_default();
        Ok((hello, status, g, clips))
    });
    match r {
        Ok((hello, status, g, clips)) => DeviceState {
            clips: {
                let done = synced_keys(droplet_dir);
                clips
                    .into_iter()
                    .map(|clip| ClipRow {
                        synced: done.contains(&key(&clip)),
                        clip,
                    })
                    .collect()
            },
            connected: true,
            hello: Some(hello),
            status: Some(status),
            gestures_error: g.as_ref().err().cloned(),
            gestures: g.ok(),
            error: None,
        },
        Err(e) => DeviceState {
            connected: false,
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
    let dir = droplet_dir(&state.lib.root);
    tauri::async_runtime::spawn_blocking(move || read_state(&slot, &dir))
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

fn key(c: &ClipInfo) -> String {
    format!("{} {}", c.start, c.id)
}

/// Clips already copied, from `<library>/droplet/synced.txt` ("start id" lines).
fn synced_keys(dir: &Path) -> HashSet<String> {
    std::fs::read_to_string(dir.join("synced.txt"))
        .map(|t| {
            t.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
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
    app: AppHandle,
    slot: DeviceSlot,
    delete: bool,
    dir: PathBuf,
    queue: impl Fn(PathBuf) -> Result<(), String>,
) {
    let mut errors = Vec::new();
    let (mut imported, mut deleted, mut kept) = (0, 0, 0);
    let todo: Vec<ClipInfo> = match with_client(&slot, |c| c.clips()) {
        Ok(list) => {
            let done = synced_keys(&dir);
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
            .and_then(|_| copy_clip(&slot, &dir, c, &mut on))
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
        let line = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("synced.txt"))
            .and_then(|mut f| writeln!(f, "{}", key(c)));
        if let Err(e) = line {
            errors.push(format!("synced.txt: {e}"));
            kept += 1;
            continue;
        }
        if delete && whole {
            match with_client(&slot, |cl| cl.delete_clip(c)) {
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
/// `<library>/droplet/` (a stereo FLAC, plus the raw stream under `raw/`),
/// imports it, and with `delete` removes it from the Droplet once the FLAC
/// has been read back whole. Returns at once; progress comes as
/// `lake://device-sync` events.
#[tauri::command]
pub fn device_sync(
    app: AppHandle,
    slot: State<'_, DeviceSlot>,
    sync: State<'_, SyncState>,
    state: State<'_, AppState>,
    delete: bool,
) -> Result<(), String> {
    if sync.0.swap(true, Ordering::SeqCst) {
        return Err("a sync is already running".into());
    }
    let flag = sync.0.clone();
    let slot = slot.inner().clone();
    let dir = droplet_dir(&state.lib.root);
    let (jobs, queued, status) = (
        state.jobs.clone(),
        state.queued.clone(),
        state.status.clone(),
    );
    std::thread::spawn(move || {
        let a2 = app.clone();
        let queue = move |p: PathBuf| {
            crate::queue_imports(&a2, &jobs, &queued, &status, vec![p]).map_err(|e| e.to_string())
        };
        run_sync(app, slot, delete, dir, queue);
        flag.store(false, Ordering::SeqCst);
    });
    Ok(())
}
