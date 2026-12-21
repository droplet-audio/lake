//! Lake updates itself: a check at launch and once a day (when the person
//! allows it), a background download verified against the release key, and
//! an install that happens when Lake quits or when the person clicks Restart.
//! Lake never restarts on its own, and never while it records, imports,
//! transcribes or downloads a model.
//!
//! The rules (which versions to accept, when to check, the rollback
//! signature) live in [`rules`]; this file wires them to Tauri.
//!
//! Build-time settings (environment variables read by `cargo build`):
//!
//! - `LAKE_UPDATER_PUBKEY`: the `tauri signer` public key. Without it the
//!   build cannot update itself (every developer build).
//! - `LAKE_UPDATE_URL`: the feed, with `{channel}` for `stable` or `beta`,
//!   e.g. `https://example.com/lake/{channel}.json?v={{current_version}}`.
//! - `LAKE_UPDATE_CONSENT`: `on` (default: checks are on until turned off in
//!   Settings), `opt-in` (checks start off) or `ask` (the first launch asks,
//!   with "Check automatically" as the default).
//!
//! At run time `LAKE_UPDATE_URL` may point a copy at another feed (a staging
//! feed, a test). The public key cannot be changed at run time.

pub mod rules;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use semver::Version;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

use rules::{Channel, Consent, Failure, FailureKind, Prefs, Verdict};

pub const PUBKEY: &str = match option_env!("LAKE_UPDATER_PUBKEY") {
    Some(k) => k,
    None => "",
};
const FEED: &str = match option_env!("LAKE_UPDATE_URL") {
    Some(u) => u,
    None => "",
};

/// The first background check waits this long, so it never competes with
/// start-up.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
/// The scheduler wakes this often to see whether a check is due (a laptop
/// that slept through the daily check catches up within this time).
const TICK: Duration = Duration::from_secs(30 * 60);
/// The feed request (a few kilobytes) may take this long in all.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// Connecting to the feed or the download host may take this long.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A download has no limit on its total time (a 100 MB installer on a slow
/// link takes many minutes); it fails only when no byte arrives for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// No installer comes near this size. The feed is not trusted, so a download
/// it points at is cut off here rather than filling memory.
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
/// Download progress reaches the UI at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

pub const EVENT: &str = "lake://update";

/// Where the updater is in its work. `Ready` stays until Lake installs or a
/// newer version replaces it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    /// Check now found this version and has not downloaded it: the person
    /// decides (Install update). A background check never stops here.
    Available {
        version: String,
        notes: String,
        rollback: bool,
    },
    Downloading {
        version: String,
        done: u64,
        total: Option<u64>,
    },
    Ready {
        version: String,
        notes: String,
        /// The feed sent this copy back to an earlier version.
        rollback: bool,
    },
    Installing {
        version: String,
    },
    Error {
        message: String,
    },
}

/// Everything the UI shows about updates, sent whole on every change.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    /// False for builds that cannot update themselves; `reason` says why.
    pub supported: bool,
    pub reason: Option<String>,
    pub current: String,
    pub channel: Channel,
    /// `None` until the person has chosen.
    pub auto: Option<bool>,
    pub consent: Consent,
    /// The host the check goes to, so the UI can name it.
    pub feed_host: Option<String>,
    pub last_checked: Option<Timestamp>,
    pub phase: Phase,
}

/// Why the feed is being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// The schedule: download what is offered, quietly.
    Background,
    /// Check now: say what is offered and stop there.
    Look,
    /// Install update, pressed after a look: download what is offered.
    Fetch,
}

struct Downloaded {
    update: Update,
    bytes: Vec<u8>,
}

pub struct Updates {
    prefs_path: PathBuf,
    prefs: Mutex<Prefs>,
    phase: Mutex<Phase>,
    ready: Mutex<Option<Downloaded>>,
    running: AtomicBool,
    wake: tokio::sync::Notify,
    /// Stops a download in progress (the channel it was for was switched away).
    cancel_download: tokio::sync::Notify,
    unsupported: Option<String>,
    current: Version,
}

impl Updates {
    /// `current` is the app's own version, the one the updater plugin compares with.
    pub fn new(config_dir: PathBuf, current: Version) -> Arc<Updates> {
        let prefs_path = config_dir.join("updates.json");
        Arc::new(Updates {
            prefs: Mutex::new(Prefs::load(&prefs_path)),
            prefs_path,
            phase: Mutex::new(Phase::Idle),
            ready: Mutex::new(None),
            running: AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
            cancel_download: tokio::sync::Notify::new(),
            unsupported: unsupported_reason(),
            current,
        })
    }

    pub fn info(&self) -> UpdateInfo {
        let prefs = self.prefs.lock().unwrap().clone();
        let consent = Consent::parse(option_env!("LAKE_UPDATE_CONSENT"));
        UpdateInfo {
            supported: self.unsupported.is_none(),
            reason: self.unsupported.clone(),
            current: self.current.to_string(),
            channel: prefs.channel,
            // "ask" needs to know that nobody has answered yet; elsewhere the
            // switch shows what Lake does
            auto: match consent {
                Consent::Ask => prefs.auto,
                _ => Some(prefs.auto_enabled(consent)),
            },
            consent,
            feed_host: tauri::Url::parse(&feed_template())
                .ok()
                .and_then(|u| u.host_str().map(str::to_string)),
            last_checked: prefs.last_success,
            phase: self.phase.lock().unwrap().clone(),
        }
    }

    fn set_phase(&self, app: &AppHandle, phase: Phase) {
        *self.phase.lock().unwrap() = phase;
        let _ = app.emit(EVENT, self.info());
    }

    fn save_prefs(&self, f: impl FnOnce(&mut Prefs)) {
        let mut p = self.prefs.lock().unwrap();
        f(&mut p);
        if let Err(e) = p.save(&self.prefs_path) {
            tracing::warn!("cannot save update settings: {e}");
        }
    }

    /// The person changed a setting. A channel switch drops a download made
    /// for the other channel; turning checks on checks at once when due.
    pub fn set_prefs(&self, app: &AppHandle, auto: Option<bool>, channel: Option<Channel>) {
        let mut channel_changed = false;
        self.save_prefs(|p| {
            if let Some(a) = auto {
                p.auto = Some(a);
            }
            if let Some(c) = channel {
                if p.channel != c {
                    p.channel = c;
                    // the next check must ask the new channel, now
                    p.last_success = None;
                    p.last_attempt = None;
                    channel_changed = true;
                }
            }
        });
        if channel_changed && !matches!(*self.phase.lock().unwrap(), Phase::Installing { .. }) {
            // a download under way is for the old channel: stop it now
            self.cancel_download.notify_waiters();
            *self.ready.lock().unwrap() = None;
            *self.phase.lock().unwrap() = Phase::Idle;
        }
        let _ = app.emit(EVENT, self.info());
        self.wake.notify_one();
    }

    /// Run the background schedule for the life of the app.
    pub fn spawn_scheduler(self: &Arc<Self>, app: AppHandle) {
        if self.unsupported.is_some() {
            return;
        }
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FIRST_CHECK_DELAY).await;
            // the first pass is Lake opening; after that the daily schedule
            let mut opening = true;
            loop {
                let due = {
                    let p = me.prefs.lock().unwrap();
                    let now = Timestamp::now();
                    p.auto_enabled(Consent::parse(option_env!("LAKE_UPDATE_CONSENT")))
                        && (rules::check_due(&p, now)
                            || (opening && rules::launch_check_due(&p, now)))
                };
                opening = false;
                if due {
                    me.check(&app, Ask::Background).await;
                }
                tokio::select! {
                    _ = me.wake.notified() => {}
                    _ = tokio::time::sleep(TICK) => {}
                }
            }
        });
    }

    /// Ask the feed, and (unless this is only a look) download what it
    /// offers. A second call while one runs returns at once; the running one
    /// reports through events.
    pub async fn check(self: &Arc<Self>, app: &AppHandle, ask: Ask) -> UpdateInfo {
        if let Some(reason) = &self.unsupported {
            self.set_phase(
                app,
                Phase::Error {
                    message: reason.clone(),
                },
            );
            return self.info();
        }
        if self.running.swap(true, Ordering::SeqCst) {
            return self.info();
        }
        struct Done<'a>(&'a AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _done = Done(&self.running);

        let ready_version = self
            .ready
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.update.version.clone());
        let before = self.phase.lock().unwrap().clone();
        // a background check never hides a finished download behind a spinner,
        // and Install update goes from "available" straight to the download
        if ask == Ask::Look || (ask == Ask::Background && ready_version.is_none()) {
            self.set_phase(app, Phase::Checking);
        }
        let started = Timestamp::now();
        let channel = self.prefs.lock().unwrap().channel;
        let outcome = self
            .check_inner(app, ready_version.as_deref(), ask == Ask::Look)
            .await;
        if self.prefs.lock().unwrap().channel != channel {
            // the person switched channel meanwhile: this answer is for the old
            // one, so ask again (the scheduler holds the wake-up until it waits)
            self.wake.notify_one();
            if self.ready.lock().unwrap().is_none() {
                self.set_phase(app, Phase::Idle);
            }
            return self.info();
        }
        // The feed answered when the check went through, and also when what
        // it offered was refused: asking again within the hour would only
        // fetch the same refused file again, so that waits for the daily check.
        let answered = match &outcome {
            Ok(_) => true,
            Err(f) => f.kind == FailureKind::Refused,
        };
        self.save_prefs(|p| {
            p.last_attempt = Some(started);
            if answered {
                p.last_success = Some(started);
            }
        });
        match outcome {
            Ok(Some(phase)) => self.set_phase(app, phase),
            // a download kept from before still stands, whatever this check found
            Ok(None) | Err(_) if self.ready.lock().unwrap().is_some() => {
                if let Err(f) = &outcome {
                    tracing::warn!("update check failed: {}", f.detail);
                }
                if matches!(before, Phase::Ready { .. }) {
                    self.set_phase(app, before);
                }
            }
            Ok(None) => {
                tracing::info!("update check: nothing new");
                self.set_phase(app, Phase::UpToDate);
            }
            Err(f) => {
                tracing::warn!("update check failed: {}", f.detail);
                self.set_phase(app, Phase::Error { message: f.message });
            }
        }
        self.info()
    }

    /// `Ok(Some(phase))`: a new phase to show; `Ok(None)`: nothing new.
    /// With `look_only` an offer is reported as `Available` and not downloaded.
    async fn check_inner(
        &self,
        app: &AppHandle,
        ready_version: Option<&str>,
        look_only: bool,
    ) -> Result<Option<Phase>, Failure> {
        let channel = self.prefs.lock().unwrap().channel;
        // registered before anything else, so a channel switch at any later
        // point stops the download
        let cancelled = self.cancel_download.notified();
        tokio::pin!(cancelled);
        cancelled.as_mut().enable();
        let url: tauri::Url = rules::feed_url(&feed_template(), channel)
            .parse()
            .map_err(|e| Failure::other(format!("bad update URL: {e}")))?;
        let updater = app
            .updater_builder()
            .endpoints(vec![url])
            .map_err(failure)?
            .timeout(CHECK_TIMEOUT)
            .configure_client(|c| {
                c.connect_timeout(CONNECT_TIMEOUT)
                    .read_timeout(STALL_TIMEOUT)
            })
            // any other version comes back to `judge`, which alone decides
            .version_comparator(|current, remote| remote.version != current)
            .build()
            .map_err(failure)?;
        let mut update = match updater.check().await {
            Ok(Some(u)) => u,
            Ok(None) => return Ok(None),
            // the channel has no release yet (or the host answered without one)
            Err(tauri_plugin_updater::Error::ReleaseNotFound) => return Ok(None),
            Err(e) => return Err(failure(e)),
        };
        // `CHECK_TIMEOUT` is for the feed request. The updater would apply it
        // to the whole download too, and no installer arrives in 30 s on a
        // slow link; the download is bounded by `STALL_TIMEOUT` instead.
        update.timeout = None;
        let offered = rules::parse_version(&update.version).ok_or_else(|| {
            Failure::refused(
                "The update server offered something that is not a Lake version.",
                format!("the feed offers '{}', not a version", update.version),
            )
        })?;
        let verdict = rules::judge(
            &self.current,
            &offered,
            &update.raw_json,
            channel,
            PUBKEY,
            Timestamp::now(),
        );
        let rollback = match verdict {
            Verdict::Upgrade => false,
            Verdict::Rollback => true,
            Verdict::Skip(why) => {
                tracing::info!("update {} skipped: {why}", update.version);
                // a newer download kept from before still stands
                return Ok(None);
            }
        };
        if ready_version == Some(update.version.as_str()) {
            return Ok(None);
        }
        let version = update.version.clone();
        let notes = update.body.clone().unwrap_or_default();
        if look_only {
            tracing::info!("update {version} is available; waiting for Install update");
            return Ok(Some(Phase::Available {
                version,
                notes,
                rollback,
            }));
        }
        self.set_phase(
            app,
            Phase::Downloading {
                version: version.clone(),
                done: 0,
                total: None,
            },
        );
        let mut done = 0u64;
        let mut last = Instant::now();
        let too_big = tokio::sync::Notify::new();
        let download = update.download(
            |chunk, total| {
                done += chunk as u64;
                if done > MAX_DOWNLOAD_BYTES || total.is_some_and(|t| t > MAX_DOWNLOAD_BYTES) {
                    too_big.notify_one();
                    return;
                }
                if last.elapsed() >= PROGRESS_EVERY {
                    last = Instant::now();
                    self.set_phase(
                        app,
                        Phase::Downloading {
                            version: version.clone(),
                            done,
                            total,
                        },
                    );
                }
            },
            || {},
        );
        let bytes = tokio::select! {
            r = download => r.map_err(failure)?,
            _ = too_big.notified() => {
                return Err(Failure::refused(
                    "The update is larger than any Lake installer, so it was not downloaded.",
                    format!(
                        "update {version} is over {} MB; download stopped",
                        MAX_DOWNLOAD_BYTES / (1024 * 1024)
                    ),
                ));
            }
            _ = &mut cancelled => {
                tracing::info!("update {version} dropped: the channel changed during the download");
                return Ok(None);
            }
        };
        // `download` has verified the signature and the signed version
        if self.prefs.lock().unwrap().channel != channel {
            tracing::info!("update {version} dropped: the channel changed during the download");
            return Ok(None);
        }
        tracing::info!(
            "update {version} downloaded and verified ({} bytes{})",
            bytes.len(),
            if rollback { ", rollback" } else { "" }
        );
        *self.ready.lock().unwrap() = Some(Downloaded { update, bytes });
        Ok(Some(Phase::Ready {
            version,
            notes,
            rollback,
        }))
    }

    /// Install the downloaded version and start it. The caller has made sure
    /// Lake is idle. On Windows the installer takes over and reopens Lake.
    pub fn install_and_restart(&self, app: &AppHandle) -> Result<(), String> {
        let Some(d) = self.ready.lock().unwrap().take() else {
            // a second click while the first one installs
            if matches!(*self.phase.lock().unwrap(), Phase::Installing { .. }) {
                return Ok(());
            }
            return Err("There is no update ready to install.".into());
        };
        self.set_phase(
            app,
            Phase::Installing {
                version: d.update.version.clone(),
            },
        );
        match d.update.install(&d.bytes) {
            Ok(()) => {
                tracing::info!("installed {}; restarting", d.update.version);
                app.restart();
            }
            Err(e) => {
                let message = rules::explain(&e.to_string());
                tracing::warn!("install failed: {e}");
                self.set_phase(
                    app,
                    Phase::Error {
                        message: message.clone(),
                    },
                );
                Err(message)
            }
        }
    }

    /// Lake is quitting: put a downloaded update in place so the next launch
    /// is the new version. Nothing reopens, and nothing is asked: where the
    /// install needs a password (a .deb or .rpm, a Lake.app the person cannot
    /// replace), the update waits for a click on Restart to update instead.
    pub fn install_on_exit(&self) {
        let Some(d) = self.ready.lock().unwrap().take() else {
            return;
        };
        if !installs_without_asking() {
            tracing::info!(
                "update {} not installed on quit: it needs a password here; Restart to update installs it",
                d.update.version
            );
            return;
        }
        let update = d.update.restart_after_install(false);
        match update.install(&d.bytes) {
            Ok(()) => tracing::info!("installed {} on quit", update.version),
            Err(e) => tracing::warn!("install on quit failed: {e}"),
        }
    }
}

/// Turn an updater error into what the person reads and how soon to retry.
fn failure(e: tauri_plugin_updater::Error) -> Failure {
    use tauri_plugin_updater::Error as E;
    let detail = e.to_string();
    match e {
        E::Minisign(_)
        | E::Base64(_)
        | E::SignatureUtf8(_)
        | E::SignedVersionMismatch { .. }
        | E::MissingSignedVersion => Failure::refused(rules::SIGNATURE_REFUSED, detail),
        E::TargetNotFound(_) | E::TargetsNotFound(_) => Failure::refused(
            "There is no update for this kind of installation yet.",
            detail,
        ),
        E::Reqwest(_) | E::Network(_) | E::Io(_) => Failure::unreachable(detail),
        _ => Failure::other(detail),
    }
}

/// Can a downloaded update be installed without a password prompt?
fn installs_without_asking() -> bool {
    use tauri::utils::config::BundleType;
    match tauri::utils::platform::bundle_type() {
        // dpkg and rpm run as root, through pkexec
        Some(BundleType::Deb | BundleType::Rpm) => false,
        // the updater swaps Lake.app inside its folder; where the person
        // cannot write there it asks for an administrator
        Some(BundleType::App) => std::env::current_exe()
            .ok()
            .and_then(|exe| rules::app_bundle_of(&exe))
            .and_then(|app| app.parent().map(rules::dir_is_writable))
            .unwrap_or(false),
        // the AppImage replaces its own file; the NSIS installer is per user
        _ => true,
    }
}

/// The feed URL template: the run-time override, else the compiled-in one.
fn feed_template() -> String {
    std::env::var("LAKE_UPDATE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| FEED.to_string())
}

/// Why this copy cannot update itself, if it cannot.
fn unsupported_reason() -> Option<String> {
    if PUBKEY.trim().is_empty() || FEED.trim().is_empty() {
        return Some("This is a developer build of Lake, so it doesn't update itself.".into());
    }
    if tauri::utils::platform::bundle_type().is_none() {
        return Some(
            "This copy of Lake wasn't installed from a Lake installer, so it can't update itself."
                .into(),
        );
    }
    None
}
