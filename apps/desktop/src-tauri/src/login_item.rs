//! "Open Lake at login": the person's own choice in Settings, kept by the
//! operating system and not by Lake, so what Settings shows is what will
//! happen at the next login.
//!
//! | OS | Where it lives |
//! |---|---|
//! | macOS | `~/Library/LaunchAgents/audio.droplet.lake.plist` |
//! | Windows | the per-user `Run` registry key, value `Lake` |
//! | Linux | `~/.config/autostart/Lake.desktop` |
//!
//! Only an installed copy offers it: a build run from a source tree would
//! register a path inside `target/`.
//!
//! macOS: a launch agent rather than `SMAppService`, because it works for a
//! copy of Lake that is not signed by a Developer ID, and on every macOS Lake
//! supports. `scripts/install-macos.sh --open-at-login` writes the same file;
//! `scripts/release/test_release.py` holds the two to the same label and keys.

use std::path::PathBuf;

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use serde::Serialize;

/// The launch agent's label and file name on macOS (Lake's bundle identifier).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MACOS_LABEL: &str = "audio.droplet.lake";
/// The name of the registry value (Windows) and of the autostart entry (Linux).
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub const NAME: &str = "Lake";

/// launchd ends every process a job leaves behind when the job's own process
/// exits. "Restart to update" starts the new Lake from the old one, so without
/// this a Lake that was opened at login would update and not come back.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MACOS_AGENT_EXTRA: &str = "<key>AbandonProcessGroup</key>\n  <true/>";

/// What Settings shows.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LoginItemInfo {
    /// False for a copy that was not installed (a developer build).
    pub supported: bool,
    pub enabled: bool,
}

/// The program the system should start: the AppImage file itself (the binary
/// inside it lives in a mount that is gone after Lake quits), otherwise this
/// executable.
fn launch_path(appimage: Option<PathBuf>, exe: Option<PathBuf>) -> Option<PathBuf> {
    appimage.filter(|p| p.is_absolute()).or(exe)
}

/// An installed copy: on macOS a program inside an `.app` (Tauri reports every
/// macOS build as bundled, also one run from `target/`); elsewhere a program
/// that a Lake installer or AppImage carries.
fn installed() -> bool {
    if cfg!(target_os = "macos") {
        tauri::utils::platform::current_exe()
            .ok()
            .and_then(|exe| crate::updates::rules::app_bundle_of(&exe))
            .is_some()
    } else {
        tauri::utils::platform::bundle_type().is_some()
    }
}

fn entry() -> Result<AutoLaunch, String> {
    let appimage = if cfg!(target_os = "linux") {
        std::env::var_os("APPIMAGE").map(PathBuf::from)
    } else {
        None
    };
    let path = launch_path(appimage, tauri::utils::platform::current_exe().ok())
        .ok_or("Lake could not find where it is installed.")?;
    let path = path
        .to_str()
        .ok_or("Lake is installed in a folder whose name it cannot pass to the system.")?;
    let mut b = AutoLaunchBuilder::new();
    b.set_app_path(path);
    #[cfg(target_os = "macos")]
    b.set_app_name(MACOS_LABEL)
        .set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent)
        .set_bundle_identifiers(&[MACOS_LABEL])
        .set_agent_extra_config(MACOS_AGENT_EXTRA);
    #[cfg(not(target_os = "macos"))]
    b.set_app_name(NAME);
    // only this account, never the whole computer (which would need an administrator)
    #[cfg(target_os = "windows")]
    b.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    b.build().map_err(|e| e.to_string())
}

pub fn info() -> LoginItemInfo {
    if !installed() {
        return LoginItemInfo {
            supported: false,
            enabled: false,
        };
    }
    let enabled = entry().and_then(|e| e.is_enabled().map_err(|e| e.to_string()));
    if let Err(e) = &enabled {
        tracing::warn!("cannot read the open-at-login setting: {e}");
    }
    LoginItemInfo {
        supported: true,
        enabled: enabled.unwrap_or(false),
    }
}

pub fn set(enabled: bool) -> Result<LoginItemInfo, String> {
    if !installed() {
        return Err("Only an installed copy of Lake can open at login.".into());
    }
    let e = entry()?;
    let done = if enabled { e.enable() } else { e.disable() };
    done.map_err(|err| {
        tracing::warn!("cannot change the open-at-login setting: {err}");
        if enabled {
            "Lake could not add itself to the programs that open at login."
        } else {
            "Lake could not remove itself from the programs that open at login."
        }
        .to_string()
    })?;
    Ok(info())
}

/// The entry holds the path Lake had when the switch was turned on. At every
/// launch, an entry that exists is written again, so a Lake that was moved
/// (or an entry written by the installer script) points at this copy.
pub fn refresh() {
    if !installed() {
        return;
    }
    match entry().and_then(|e| match e.is_enabled() {
        Ok(true) => e.enable().map_err(|e| e.to_string()),
        Ok(false) => Ok(()),
        Err(e) => Err(e.to_string()),
    }) {
        Ok(()) => {}
        Err(e) => tracing::warn!("cannot refresh the open-at-login entry: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the paths below are absolute only where a path starts with "/"
    #[cfg(unix)]
    #[test]
    fn an_appimage_is_started_by_its_file_not_by_the_binary_in_its_mount() {
        assert_eq!(
            launch_path(
                Some("/home/a/Apps/Lake.AppImage".into()),
                Some("/tmp/.mount_LakeXyz/usr/bin/lake-desktop".into())
            ),
            Some(PathBuf::from("/home/a/Apps/Lake.AppImage"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn everything_else_is_started_by_its_executable() {
        assert_eq!(
            launch_path(
                None,
                Some("/Applications/Lake.app/Contents/MacOS/Lake".into())
            ),
            Some(PathBuf::from("/Applications/Lake.app/Contents/MacOS/Lake"))
        );
        // a relative APPIMAGE is not a path the system could start
        assert_eq!(
            launch_path(
                Some("Lake.AppImage".into()),
                Some("/usr/bin/lake-desktop".into())
            ),
            Some(PathBuf::from("/usr/bin/lake-desktop"))
        );
        assert_eq!(launch_path(None, None), None);
    }

    #[test]
    fn a_copy_that_was_not_installed_does_not_offer_it() {
        // tests run from target/, which is never an installed copy
        assert_eq!(
            info(),
            LoginItemInfo {
                supported: false,
                enabled: false
            }
        );
        assert!(set(true).is_err());
    }
}
