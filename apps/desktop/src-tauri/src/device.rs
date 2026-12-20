//! The Droplet tab: status and the button gesture map of a Droplet on USB.
//! USB calls block (up to 5 s), so they run off the main thread. One
//! connection is kept and dropped on any error; the next call reconnects.
use std::sync::{Arc, Mutex};

use lake_device::{Client, DeviceError, DeviceStatus, GestureMap, Hello, Rule, UsbTransport};
use serde::Serialize;
use tauri::State;

#[derive(Default, Clone)]
pub struct DeviceSlot(Arc<Mutex<Option<Client<UsbTransport>>>>);

#[derive(Debug, Serialize)]
pub struct DeviceState {
    connected: bool,
    hello: Option<Hello>,
    status: Option<DeviceStatus>,
    /// None with `gestures_error` set when the firmware has no gesture map yet.
    gestures: Option<GestureMap>,
    gestures_error: Option<String>,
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

fn read_state(slot: &DeviceSlot) -> DeviceState {
    let r = with_client(slot, |c| {
        let hello = c.hello()?;
        let status = c.status()?;
        let g = match c.gestures() {
            Ok(m) => Ok(m),
            Err(e @ (DeviceError::Unsupported | DeviceError::Map(_))) => Err(e.to_string()),
            Err(e) => return Err(e),
        };
        Ok((hello, status, g))
    });
    match r {
        Ok((hello, status, g)) => DeviceState {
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
            error: (!matches!(e, DeviceError::NotConnected)).then(|| e.to_string()),
        },
    }
}

#[tauri::command]
pub async fn device_state(slot: State<'_, DeviceSlot>) -> Result<DeviceState, String> {
    let slot = slot.inner().clone();
    tauri::async_runtime::spawn_blocking(move || read_state(&slot))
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
