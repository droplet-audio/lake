//! The decisions behind Lake's updater, kept free of Tauri so they can be
//! tested on their own: which offered version to accept, when a check is
//! due, how the preferences file reads and writes, and how the feed URL is
//! built.
//!
//! The update feed is unsigned JSON fetched over TLS. Every installer it
//! points at carries a minisign signature that the updater plugin checks
//! against the public key compiled into Lake, together with the version the
//! installer was signed for. That stops a tampered feed from installing
//! anything Lake did not build, or from relabelling an old build as new.
//!
//! What it does not stop on its own is a feed offering an *older* genuine
//! build. Lake therefore installs an older version only when the feed carries
//! a rollback statement signed with the same release key, naming the version
//! to go back to, the bad versions it applies to, the channel and an expiry.

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use jiff::Timestamp;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};

/// A check runs at most this often in the background.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failed background check (offline, server down), wait this long
/// before the next try.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Opening Lake checks, unless it asked this recently: quitting and opening
/// again (or Restart to update itself) must not ask the feed twice in a row.
pub const LAUNCH_INTERVAL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }
}

/// How the person is asked about automatic checks. Chosen at build time
/// (`LAKE_UPDATE_CONSENT`), because it is a product decision, not a setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Consent {
    /// Checks are on until the person turns them off in Settings (the default).
    On,
    /// Checks are off until the person turns them on in Settings.
    OptIn,
    /// The first launch asks once, with "Check automatically" as the default
    /// button.
    Ask,
}

impl Consent {
    pub fn parse(s: Option<&str>) -> Consent {
        match s.map(str::trim) {
            Some("ask") => Consent::Ask,
            Some("opt-in") => Consent::OptIn,
            _ => Consent::On,
        }
    }
}

/// What Lake remembers about updates on this computer (not in the library:
/// a library can move between computers, an installation cannot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Prefs {
    /// `None` until the person has answered or flipped the switch.
    pub auto: Option<bool>,
    pub channel: Channel,
    /// The last check that got an answer from the feed.
    pub last_success: Option<Timestamp>,
    /// The last check of any outcome.
    pub last_attempt: Option<Timestamp>,
}

impl Prefs {
    /// A missing or damaged file gives the defaults: updates must never be
    /// the reason Lake fails to start.
    pub fn load(path: &Path) -> Prefs {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Written to a temporary file and renamed, so a crash mid-write leaves
    /// the old file whole.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    /// What the person chose, or the build's default while they have not.
    pub fn auto_enabled(&self, consent: Consent) -> bool {
        self.auto.unwrap_or(consent == Consent::On)
    }
}

/// Is a background check due? Daily after a good answer, hourly after a
/// failure, and at once when there has never been one. A clock that jumped
/// backwards counts as due rather than waiting out the gap.
pub fn check_due(prefs: &Prefs, now: Timestamp) -> bool {
    let since = |t: Option<Timestamp>| t.map(|t| now.duration_since(t));
    let older_than = |d: Option<jiff::SignedDuration>, limit: Duration| match d {
        None => true,
        Some(d) if d.is_negative() => true,
        Some(d) => d.unsigned_abs() >= limit,
    };
    older_than(since(prefs.last_success), CHECK_INTERVAL)
        && older_than(since(prefs.last_attempt), RETRY_INTERVAL)
}

/// Should Lake check as it opens? Yes, whatever the daily schedule says: a
/// person who opens Lake expects it to know about a release from an hour
/// ago. Only a check in the last ten minutes (`LAUNCH_INTERVAL`) is not
/// repeated.
pub fn launch_check_due(prefs: &Prefs, now: Timestamp) -> bool {
    match prefs.last_attempt.map(|t| now.duration_since(t)) {
        None => true,
        Some(d) if d.is_negative() => true,
        Some(d) => d.unsigned_abs() >= LAUNCH_INTERVAL,
    }
}

/// The feed URL for a channel. `{channel}` is Lake's own placeholder; the
/// updater fills `{{current_version}}`, `{{target}}`, `{{arch}}` and
/// `{{bundle_type}}` itself.
pub fn feed_url(template: &str, channel: Channel) -> String {
    template.replace("{channel}", channel.as_str())
}

/// What to do with the version a feed offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Newer than this copy: download and offer it.
    Upgrade,
    /// Older, and the feed carries a valid signed rollback for this version.
    Rollback,
    /// Nothing to do; the reason is for the log.
    Skip(String),
}

/// The signed part of a rollback. Its text form is what the release key
/// signs; see [`RollbackStatement::message`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct RollbackStatement {
    pub channel: Channel,
    /// The version the feed now serves.
    pub to: String,
    /// The versions that must go back to `to`.
    pub from: Vec<String>,
    /// After this moment the statement is ignored, so an old rollback cannot
    /// be replayed against a later fix that reuses a number.
    pub expires: Timestamp,
    /// Base64 of a minisign signature file over `message()`, as written by
    /// `tauri signer sign`.
    pub signature: String,
}

impl RollbackStatement {
    /// The exact bytes the release key signs. One field per line, versions
    /// sorted, so the signer and Lake always build the same text.
    pub fn message(&self) -> String {
        let mut from = self.from.clone();
        from.sort();
        format!(
            "lake-rollback v1\nchannel={}\nto={}\nfrom={}\nexpires={}\n",
            self.channel.as_str(),
            self.to,
            from.join(","),
            self.expires
        )
    }
}

/// Decide what to do with `offered` when this copy is `current`.
///
/// `raw` is the whole feed document (the updater hands it over untouched);
/// Lake's own fields live under `"lake"`.
pub fn judge(
    current: &Version,
    offered: &Version,
    raw: &serde_json::Value,
    channel: Channel,
    pubkey: &str,
    now: Timestamp,
) -> Verdict {
    if offered > current {
        return Verdict::Upgrade;
    }
    if offered == current {
        return Verdict::Skip("already on this version".into());
    }
    let Some(rb) = raw.pointer("/lake/rollback") else {
        return Verdict::Skip(format!("{offered} is older and the feed has no rollback"));
    };
    let rb: RollbackStatement = match serde_json::from_value(rb.clone()) {
        Ok(r) => r,
        Err(e) => return Verdict::Skip(format!("unreadable rollback: {e}")),
    };
    if rb.channel != channel {
        return Verdict::Skip("rollback is for another channel".into());
    }
    if parse_version(&rb.to).as_ref() != Some(offered) {
        return Verdict::Skip("rollback names a different version than the feed".into());
    }
    if !rb
        .from
        .iter()
        .any(|v| parse_version(v).as_ref() == Some(current))
    {
        return Verdict::Skip(format!("rollback does not apply to {current}"));
    }
    if now >= rb.expires {
        return Verdict::Skip("rollback has expired".into());
    }
    match verify(pubkey, rb.message().as_bytes(), &rb.signature) {
        Ok(()) => Verdict::Rollback,
        Err(e) => Verdict::Skip(format!("rollback signature rejected: {e}")),
    }
}

pub fn parse_version(s: &str) -> Option<Version> {
    Version::parse(s.trim().trim_start_matches('v')).ok()
}

/// Check a `tauri signer` signature (base64 of a minisign `.sig` file) over
/// `data` with a `tauri signer` public key (base64 of a minisign `.pub` file).
pub fn verify(pubkey_b64: &str, data: &[u8], signature_b64: &str) -> Result<(), String> {
    let b64 = |s: &str| -> Result<String, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(s.trim())
            .map_err(|e| format!("not base64: {e}"))?;
        String::from_utf8(bytes).map_err(|e| format!("not text: {e}"))
    };
    let pk = PublicKey::decode(&b64(pubkey_b64)?).map_err(|e| format!("public key: {e}"))?;
    let sig = Signature::decode(&b64(signature_b64)?).map_err(|e| format!("signature: {e}"))?;
    pk.verify(data, &sig, true)
        .map_err(|e| format!("does not match: {e}"))
}

/// What the person reads when a download fails the signature check.
pub const SIGNATURE_REFUSED: &str =
    "The update did not pass Lake's signature check, so it was not installed.";
const UNREACHABLE: &str = "Couldn't reach the update server. Lake will try again later.";

/// How soon a failed check is worth repeating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// Offline, a server error, a download that stalled: try again within
    /// the hour (`RETRY_INTERVAL`).
    Unreachable,
    /// The feed answered and what it offered was refused (signature, signed
    /// version, size, no build for this installation). The same answer would
    /// be refused again, so the next try is the daily check.
    Refused,
}

/// A failed check or download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    /// One sentence for the person.
    pub message: String,
    /// The underlying error, for the log.
    pub detail: String,
}

impl Failure {
    pub fn unreachable(detail: impl Into<String>) -> Failure {
        Failure {
            kind: FailureKind::Unreachable,
            message: UNREACHABLE.into(),
            detail: detail.into(),
        }
    }

    pub fn refused(message: impl Into<String>, detail: impl Into<String>) -> Failure {
        Failure {
            kind: FailureKind::Refused,
            message: message.into(),
            detail: detail.into(),
        }
    }

    /// Anything unforeseen: shown as it is, retried within the hour.
    pub fn other(detail: impl Into<String>) -> Failure {
        let detail = detail.into();
        Failure {
            kind: FailureKind::Unreachable,
            message: format!("The update failed: {detail}"),
            detail,
        }
    }
}

/// `Lake.app` for an executable at `Lake.app/Contents/MacOS/<name>`.
pub fn app_bundle_of(exe: &Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app";
    shaped.then(|| app.to_path_buf())
}

/// Can this process create entries in `dir`? Asked by trying: permission
/// bits alone miss ACLs, read-only volumes and App Translocation.
pub fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".lake-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Turn an install error into one sentence a person can act on.
pub fn explain(err: &str) -> String {
    let e = err.to_ascii_lowercase();
    if e.contains("signature")
        || e.contains("signed for")
        || e.contains("signed version")
        || e.contains("minisign")
    {
        SIGNATURE_REFUSED.into()
    } else if e.contains("permission denied")
        || e.contains("read-only")
        || e.contains("os error 13")
    {
        if cfg!(target_os = "macos") {
            "Lake can't replace itself where it is. Move Lake to Applications, then try again."
                .into()
        } else {
            "Lake doesn't have permission to replace its own files.".into()
        }
    } else if e.contains("dns")
        || e.contains("connect")
        || e.contains("timed out")
        || e.contains("network")
        || e.contains("request")
        || e.contains("status code")
    {
        UNREACHABLE.into()
    } else if e.contains("target") && e.contains("not found") {
        "There is no update for this kind of installation yet.".into()
    } else {
        format!("The update failed: {err}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A key made for these tests only (`tauri signer generate --ci -p ""`);
    // it signs nothing outside this file.
    const TEST_PUBKEY: &str = include_str!("testdata/test-key.pub");
    const SIGNED_STATEMENT: &str = include_str!("testdata/rollback-statement.json");

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn feed_with(rb: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "version": "0.2.4", "lake": { "rollback": rb } })
    }

    fn signed() -> serde_json::Value {
        serde_json::from_str(SIGNED_STATEMENT).unwrap()
    }

    const BEFORE_EXPIRY: &str = "2027-01-01T00:00:00Z";

    #[test]
    fn newer_is_an_upgrade_and_equal_is_skipped() {
        let raw = serde_json::json!({});
        let now = Timestamp::now();
        assert_eq!(
            judge(&v("0.2.4"), &v("0.3.0"), &raw, Channel::Stable, "", now),
            Verdict::Upgrade
        );
        assert!(matches!(
            judge(&v("0.3.0"), &v("0.3.0"), &raw, Channel::Stable, "", now),
            Verdict::Skip(_)
        ));
    }

    #[test]
    fn prerelease_orders_below_its_release() {
        let raw = serde_json::json!({});
        let now = Timestamp::now();
        assert_eq!(
            judge(
                &v("0.3.0-beta.2"),
                &v("0.3.0"),
                &raw,
                Channel::Beta,
                "",
                now
            ),
            Verdict::Upgrade
        );
        assert_eq!(
            judge(
                &v("0.3.0-beta.1"),
                &v("0.3.0-beta.2"),
                &raw,
                Channel::Beta,
                "",
                now
            ),
            Verdict::Upgrade
        );
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.3.0-beta.2"),
                &raw,
                Channel::Beta,
                "",
                now
            ),
            Verdict::Skip(_)
        ));
    }

    #[test]
    fn older_without_rollback_is_never_installed() {
        let raw = serde_json::json!({ "version": "0.2.4" });
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &raw,
                Channel::Stable,
                TEST_PUBKEY,
                ts(BEFORE_EXPIRY)
            ),
            Verdict::Skip(_)
        ));
    }

    #[test]
    fn signed_rollback_is_accepted_for_the_bad_version() {
        let raw = feed_with(signed());
        assert_eq!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &raw,
                Channel::Stable,
                TEST_PUBKEY,
                ts(BEFORE_EXPIRY)
            ),
            Verdict::Rollback
        );
        // the signed text uses `from` exactly as written, so even a
        // harmless-looking respelling breaks the signature
        let mut rb = signed();
        rb["from"] = serde_json::json!(["v0.3.0"]);
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(rb),
                Channel::Stable,
                TEST_PUBKEY,
                ts(BEFORE_EXPIRY)
            ),
            Verdict::Skip(_)
        ));
    }

    #[test]
    fn rollback_is_refused_when_anything_is_off() {
        let now = ts(BEFORE_EXPIRY);
        // another version than the bad one
        assert!(matches!(
            judge(
                &v("0.3.1"),
                &v("0.2.4"),
                &feed_with(signed()),
                Channel::Stable,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
        // another channel
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(signed()),
                Channel::Beta,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
        // the feed offers a different build than the statement names
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.3"),
                &feed_with(signed()),
                Channel::Stable,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
        // expired
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(signed()),
                Channel::Stable,
                TEST_PUBKEY,
                ts("2030-01-01T00:00:00Z")
            ),
            Verdict::Skip(_)
        ));
        // tampered: widen the bad versions
        let mut rb = signed();
        rb["from"] = serde_json::json!(["0.3.0", "0.3.1"]);
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(rb),
                Channel::Stable,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
        // tampered: push the expiry out
        let mut rb = signed();
        rb["expires"] = serde_json::json!("2031-01-01T00:00:00Z");
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(rb),
                Channel::Stable,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
        // signed by another key
        let other = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDJEODhEMDZBOTdFM0QyMjcKUldRbjB1T1hhdENJTFEzc0JSVkJzN3R3QkppcjljK3lDQkZGQTVUWGdkTFB1SVBsb09xME4wTG0K";
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(signed()),
                Channel::Stable,
                other,
                now
            ),
            Verdict::Skip(_)
        ));
        // no key compiled in
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(signed()),
                Channel::Stable,
                "",
                now
            ),
            Verdict::Skip(_)
        ));
        // garbage
        assert!(matches!(
            judge(
                &v("0.3.0"),
                &v("0.2.4"),
                &feed_with(serde_json::json!("yes")),
                Channel::Stable,
                TEST_PUBKEY,
                now
            ),
            Verdict::Skip(_)
        ));
    }

    #[test]
    fn statement_message_is_stable() {
        let rb: RollbackStatement = serde_json::from_value(signed()).unwrap();
        assert_eq!(
            rb.message(),
            "lake-rollback v1\nchannel=stable\nto=0.2.4\nfrom=0.3.0\nexpires=2027-01-15T00:00:00Z\n"
        );
    }

    #[test]
    fn checks_are_daily_and_retried_hourly() {
        let now = ts("2026-12-20T12:00:00Z");
        let mut p = Prefs::default();
        assert!(check_due(&p, now), "never checked");
        p.last_success = Some(ts("2026-12-20T00:00:00Z"));
        p.last_attempt = p.last_success;
        assert!(!check_due(&p, now), "checked 12 h ago");
        p.last_success = Some(ts("2026-12-19T11:59:00Z"));
        p.last_attempt = p.last_success;
        assert!(check_due(&p, now), "checked 24 h ago");
        p.last_attempt = Some(ts("2026-12-20T11:30:00Z"));
        assert!(!check_due(&p, now), "failed 30 min ago");
        p.last_attempt = Some(ts("2026-12-20T10:59:00Z"));
        assert!(check_due(&p, now), "failed over an hour ago");
        p.last_success = Some(ts("2027-06-01T00:00:00Z"));
        p.last_attempt = p.last_success;
        assert!(check_due(&p, now), "clock went backwards");
    }

    #[test]
    fn opening_lake_checks_unless_it_just_did() {
        let now = ts("2026-12-21T18:42:00Z");
        let mut p = Prefs::default();
        assert!(launch_check_due(&p, now), "never checked");
        // checked last night: the daily schedule says wait, opening Lake says ask
        p.last_success = Some(ts("2026-12-21T06:05:00Z"));
        p.last_attempt = p.last_success;
        assert!(!check_due(&p, now));
        assert!(launch_check_due(&p, now), "checked 12 h ago");
        p.last_attempt = Some(ts("2026-12-21T18:31:00Z"));
        assert!(launch_check_due(&p, now), "checked 11 min ago");
        p.last_attempt = Some(ts("2026-12-21T18:35:00Z"));
        assert!(!launch_check_due(&p, now), "checked 7 min ago");
        // a failed try a moment ago counts too: it is retried on the hour
        p.last_success = None;
        assert!(!launch_check_due(&p, now));
        p.last_attempt = Some(ts("2027-01-01T00:00:00Z"));
        assert!(launch_check_due(&p, now), "clock went backwards");
    }

    #[test]
    fn prefs_survive_damage_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("lake-prefs-{}", std::process::id()));
        let path = dir.join("updates.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Prefs::load(&path), Prefs::default());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        let p = Prefs {
            auto: Some(true),
            channel: Channel::Beta,
            last_success: Some(ts("2026-12-20T12:00:00Z")),
            last_attempt: Some(ts("2026-12-20T12:00:00Z")),
        };
        p.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), p);
        // a file from a later Lake with more fields still loads
        std::fs::write(&path, r#"{"auto": false, "channel": "beta", "future": 1}"#).unwrap();
        let q = Prefs::load(&path);
        assert_eq!(q.auto, Some(false));
        assert_eq!(q.channel, Channel::Beta);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_are_on_unless_the_build_or_the_person_says_otherwise() {
        assert_eq!(Consent::parse(None), Consent::On);
        assert_eq!(Consent::parse(Some("")), Consent::On);
        assert_eq!(Consent::parse(Some("on")), Consent::On);
        assert_eq!(Consent::parse(Some("opt-in")), Consent::OptIn);
        assert_eq!(Consent::parse(Some(" ask ")), Consent::Ask);

        let untouched = Prefs::default();
        assert!(untouched.auto_enabled(Consent::On));
        assert!(!untouched.auto_enabled(Consent::OptIn));
        assert!(!untouched.auto_enabled(Consent::Ask));
        // the person's own choice wins over every default
        for consent in [Consent::On, Consent::OptIn, Consent::Ask] {
            let off = Prefs {
                auto: Some(false),
                ..Prefs::default()
            };
            let on = Prefs {
                auto: Some(true),
                ..Prefs::default()
            };
            assert!(!off.auto_enabled(consent));
            assert!(on.auto_enabled(consent));
        }
    }

    #[test]
    fn feed_url_fills_the_channel_only() {
        assert_eq!(
            feed_url(
                "https://x.test/lake/{channel}.json?v={{current_version}}",
                Channel::Beta
            ),
            "https://x.test/lake/beta.json?v={{current_version}}"
        );
    }

    #[test]
    fn a_refusal_waits_for_the_daily_check_and_an_outage_for_the_hourly_one() {
        assert_eq!(Failure::unreachable("dns").kind, FailureKind::Unreachable);
        assert_eq!(Failure::other("odd").kind, FailureKind::Unreachable);
        assert_eq!(
            Failure::refused(SIGNATURE_REFUSED, "minisign").kind,
            FailureKind::Refused
        );
        assert!(Failure::unreachable("dns")
            .message
            .contains("Couldn't reach"));
        assert_eq!(
            Failure::other("odd").message,
            "The update failed: odd",
            "an unforeseen error is shown, not hidden"
        );
    }

    #[test]
    fn the_app_bundle_is_found_from_its_executable() {
        assert_eq!(
            app_bundle_of(Path::new("/Applications/Lake.app/Contents/MacOS/Lake")),
            Some("/Applications/Lake.app".into())
        );
        // a bare binary (cargo run) is not in a bundle
        assert_eq!(
            app_bundle_of(Path::new("/src/target/debug/lake-desktop")),
            None
        );
        assert_eq!(app_bundle_of(Path::new("/x/Contents/MacOS/Lake")), None);
    }

    #[test]
    fn a_folder_is_writable_only_when_a_file_can_be_made_in_it() {
        let dir = std::env::temp_dir().join(format!("lake-writable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(dir_is_writable(&dir));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "the probe file is removed"
        );
        assert!(!dir_is_writable(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_read_as_sentences() {
        // the updater's own wording for a relabelled build
        assert_eq!(
            explain("The update was signed for version 9.0.1 but the update endpoint announced version 9.0.2."),
            SIGNATURE_REFUSED
        );
        assert!(explain("error sending request for url").contains("Couldn't reach"));
        assert!(explain("minisign: signature mismatch").contains("signature check"));
        let denied = explain("Permission denied (os error 13)");
        assert!(denied.contains("permission") || denied.contains("Applications"));
    }
}
