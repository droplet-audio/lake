//! The note Lake writes beside every clip it copies from a Droplet
//! (`<clip>.clip.json` next to `<clip>.flac`): which Droplet, which clip and
//! when it was recorded. The import reads it, so the memory carries the time
//! the clip was recorded (not the time it was imported), its device and
//! where in it the button was pressed.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use anyhow::Result;

use crate::memory::{Memory, Source};

/// The Droplet's own bytes of a clip inside its memory's folder: the Opus of
/// both microphones exactly as the device stored it. With it the folder
/// holds every file of the clip.
pub const ORIGINAL_FILE: &str = "original.drp";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClipNote {
    /// The Droplet's serial number (its USB serial).
    pub serial: Option<String>,
    /// The clip's number on the device at the time (the device counts from
    /// what it holds, so numbers come round again).
    pub clip_id: u32,
    /// When the recording started, Unix seconds.
    pub start_unix: u32,
    /// The start is the device's guess: its clock had not been set and the
    /// clip is from before its last restart.
    pub start_estimated: bool,
    pub duration_ms: u32,
    /// Where the button press that made the clip falls, ms from its start.
    #[serde(default)]
    pub press_ms: Option<u32>,
    /// The device's cold-boot count and boot clock at the clip's start:
    /// together, what tells this clip from every other.
    #[serde(default)]
    pub boot_id: Option<u32>,
    #[serde(default)]
    pub boot_ms: Option<u64>,
    /// The device's own bytes where the sync wrote them, relative to the
    /// clip's folder, and their SHA-256. Once the clip is imported they are
    /// in the memory's folder ([`keep_original`]) and this is the name they
    /// had.
    pub raw: String,
    pub raw_sha256: String,
}

impl ClipNote {
    /// Where the note of the clip at `flac` lives.
    pub fn path_for(flac: &Path) -> PathBuf {
        flac.with_extension("clip.json")
    }

    /// The note beside `flac`, if there is a readable one.
    pub fn read(flac: &Path) -> Option<ClipNote> {
        serde_json::from_slice(&crate::library::read(&Self::path_for(flac)).ok()?).ok()
    }

    /// The device's own bytes of the clip at `flac`, where this note says
    /// they are: `raw/<file>` beside the clip, never a path that leads
    /// elsewhere.
    pub fn raw_path(&self, flac: &Path) -> Option<PathBuf> {
        let raw = Path::new(&self.raw);
        let plain = raw.components().count() == 2
            && raw.starts_with("raw")
            && raw
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        flac.parent().filter(|_| plain).map(|dir| dir.join(raw))
    }

    /// Whether this is the note of the clip the memory `m` was made from,
    /// as far as the memory says which clip that was.
    pub fn is_of(&self, m: &Memory) -> bool {
        m.source.clip_id.is_none_or(|id| id == self.clip_id)
            && m.source
                .clip_start_unix
                .is_none_or(|s| s == self.start_unix)
    }

    /// Marks a new memory as this clip: source, recording time, button press.
    pub fn apply(&self, m: &mut Memory) {
        m.source = Source {
            kind: "droplet".into(),
            device_serial: self.serial.clone(),
            clip_id: Some(self.clip_id),
            clip_start_unix: Some(self.start_unix),
            press_ms: self.press_ms,
            ..m.source.clone()
        };
        if self.start_unix >= 1_000_000_000 {
            if let Ok(t) = jiff::Timestamp::from_second(self.start_unix as i64) {
                m.started_at = Some(t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
                m.start_estimated = self.start_estimated;
            }
        }
    }

    /// Fill in where the button was pressed for a memory imported before
    /// Lake kept that: from the note still beside the clip it was imported
    /// from, if it is the note of this clip. True if it changed anything.
    pub fn fill_press(m: &mut Memory) -> bool {
        if m.source.press_ms.is_some() || m.source.kind != "droplet" {
            return false;
        }
        let Some(note) = m
            .source
            .original_path
            .as_deref()
            .and_then(|p| ClipNote::read(Path::new(p)))
        else {
            return false;
        };
        let same = m.source.clip_id == Some(note.clip_id)
            && m.source.clip_start_unix == Some(note.start_unix);
        if !same || note.press_ms.is_none() {
            return false;
        }
        m.source.press_ms = note.press_ms;
        true
    }
}

/// Moves the Droplet's own bytes of the clip the memory `m` in `dir` was
/// imported from into the memory's folder, as [`ORIGINAL_FILE`], so that the
/// folder holds every file of the clip and the bytes are stored once. They
/// are taken from where the sync put them (`raw/` beside the clip) only if
/// they are the bytes the clip's note names, written like any file that must
/// not be lost (flushed, read back, locked in a protected library) and never
/// over a file that is there; the sync's copy is removed after that, and
/// after a move that was cut off between the two. True if the file was
/// written now. Nothing happens when the memory is no synced clip or the
/// sync's copy is not there to be had.
///
/// Two kinds of clip keep the sync's copy as well, because the sync finds
/// the clip again by it ([`ledger_needs`]): one synced before notes were
/// written, and one whose bytes are named the way they were then.
pub fn keep_original(dir: &Path, m: &Memory) -> Result<bool> {
    use anyhow::Context;
    // one at a time: the app tends the clips it holds while it imports new
    // ones, and two writers of one file would share its temporary file
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let to = dir.join(ORIGINAL_FILE);
    if !m.source.is_droplet() {
        return Ok(false);
    }
    let Some(flac) = m.source.original_path.as_deref().map(Path::new) else {
        return Ok(false);
    };
    let Some(note) = ClipNote::read(flac) else {
        let data = (!to.exists()).then(|| unnoted_bytes(flac, m)).flatten();
        return match data {
            Some(data) => crate::library::write_durable(&to, &data).map(|_| true),
            None => Ok(false),
        };
    };
    let Some(raw) = note.raw_path(flac).filter(|_| note.is_of(m)) else {
        return Ok(false);
    };
    let stays = ledger_needs(&raw);
    if stays && to.exists() {
        return Ok(false);
    }
    // not there: moved already, or never kept
    let Ok(data) = crate::library::read(&raw) else {
        return Ok(false);
    };
    if crate::library::sha256_bytes(&data) != note.raw_sha256 {
        return Ok(false);
    }
    let wrote = if to.exists() {
        // a move that was cut off after the copy was made: the sync's copy
        // goes only if the folder holds these very bytes
        if crate::library::read(&to).ok().as_deref() != Some(&data[..]) {
            return Ok(false);
        }
        false
    } else {
        crate::library::write_durable(&to, &data)?;
        true
    };
    if !stays {
        std::fs::remove_file(&raw).with_context(|| format!("remove {}", raw.display()))?;
    }
    Ok(wrote)
}

/// The parts of a name the sync gave a clip's bytes before clips were told
/// apart by their stamp: `<start second>_<clip number>.drp`.
fn old_name(raw: &Path) -> Option<(&str, &str)> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    raw.file_name()?
        .to_str()?
        .strip_suffix(".drp")?
        .split_once('_')
        .filter(|(at, number)| digits(at) && digits(number))
}

/// Whether the sync still needs a clip's bytes where it put them. A line of
/// `synced.txt` from before clips were told apart by their stamp counts
/// only while the bytes it stands for are there under their old name (the
/// app's `clip_sync::Ledger::has`): without them a Droplet that still holds
/// the clip would hand it over again. A clip named the newer way is held by
/// its ledger line alone.
pub fn ledger_needs(raw: &Path) -> bool {
    old_name(raw).is_some()
}

/// The device's bytes of a clip synced before notes were written. Its FLAC
/// was named by the second the clip started and its bytes are
/// `raw/<that second>_<clip number>.drp` beside it. They are taken only if
/// the FLAC is still there and is this memory's recording, and one file
/// alone carries that second.
fn unnoted_bytes(flac: &Path, m: &Memory) -> Option<Vec<u8>> {
    let start = m
        .started_at
        .as_deref()?
        .parse::<jiff::Timestamp>()
        .ok()?
        .as_second()
        .to_string();
    let mut found = std::fs::read_dir(flac.parent()?.join("raw"))
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| old_name(p).is_some_and(|(at, _)| at == start));
    let (raw, None) = (found.next()?, found.next()) else {
        return None;
    };
    let sha = m.source.sha256.as_deref()?;
    crate::library::sha256_file(flac)
        .is_ok_and(|have| have == sha)
        .then(|| crate::library::read(&raw).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_note_sets_the_recording_time_and_device() {
        let dir = tempfile::tempdir().unwrap();
        let flac = dir.path().join("Droplet 2026-12-20 11.44.34.flac");
        let note = ClipNote {
            serial: Some("2CE413F1A9BF090D".into()),
            clip_id: 7,
            start_unix: 1_797_767_074,
            start_estimated: false,
            duration_ms: 30_000,
            press_ms: Some(28_500),
            boot_id: Some(3),
            boot_ms: Some(123_456),
            raw: "raw/x.drp".into(),
            raw_sha256: "00".into(),
        };
        assert_eq!(
            ClipNote::path_for(&flac).file_name().unwrap(),
            "Droplet 2026-12-20 11.44.34.clip.json"
        );
        std::fs::write(
            ClipNote::path_for(&flac),
            serde_json::to_vec(&note).unwrap(),
        )
        .unwrap();
        assert_eq!(ClipNote::read(&flac), Some(note.clone()));
        let mut m = Memory::new(
            "01".into(),
            Source {
                kind: "file".into(),
                original_name: Some("Droplet 2026-12-20 11.44.34.flac".into()),
                file: Some("source.flac".into()),
                ..Default::default()
            },
        );
        note.apply(&mut m);
        assert_eq!(m.source.kind, "droplet");
        assert_eq!(m.source.file.as_deref(), Some("source.flac"));
        assert_eq!(m.source.clip_id, Some(7));
        assert_eq!(m.source.press_ms, Some(28_500));
        assert_eq!(m.started_at.as_deref(), Some("2026-12-20T11:44:34Z"));
        assert_eq!(m.when(), "2026-12-20T11:44:34Z");
        // no usable clock: the memory keeps its import time
        let mut m2 = Memory::new("02".into(), Source::default());
        ClipNote {
            start_unix: 4_000,
            ..note
        }
        .apply(&mut m2);
        assert_eq!(m2.started_at, None);
        assert!(ClipNote::read(&dir.path().join("other.flac")).is_none());
    }

    #[test]
    fn a_memory_from_before_gets_its_press_from_the_note_of_its_own_clip() {
        let dir = tempfile::tempdir().unwrap();
        let flac = dir.path().join("Droplet 2026-12-20 11.44.34.flac");
        let note = ClipNote {
            serial: Some("2CE413F1A9BF090D".into()),
            clip_id: 7,
            start_unix: 1_797_767_074,
            start_estimated: false,
            duration_ms: 30_000,
            press_ms: Some(29_200),
            boot_id: None,
            boot_ms: None,
            raw: "raw/x.drp".into(),
            raw_sha256: "00".into(),
        };
        std::fs::write(
            ClipNote::path_for(&flac),
            serde_json::to_vec(&note).unwrap(),
        )
        .unwrap();
        // as an older Lake left it: the clip's device and number, no press
        let before = || {
            let mut m = Memory::new(
                "01".into(),
                Source {
                    original_path: Some(flac.to_string_lossy().into_owned()),
                    ..Default::default()
                },
            );
            note.apply(&mut m);
            m.source.press_ms = None;
            m.duration_ms = 30_000;
            m
        };
        let mut m = before();
        assert_eq!(m.pressed_at(), None);
        assert!(ClipNote::fill_press(&mut m));
        assert_eq!(m.pressed_at(), Some(29_200));
        assert!(!ClipNote::fill_press(&mut m));
        // the device uses a clip's number again: another clip's note is not this one's
        let mut other = before();
        other.source.clip_start_unix = Some(1_797_800_000);
        assert!(!ClipNote::fill_press(&mut other));
        assert_eq!(other.source.press_ms, None);
        // an imported file has no press, whatever lies beside it
        let mut file = before();
        file.source.kind = "file".into();
        assert!(!ClipNote::fill_press(&mut file));
        // a stamp past the end of the recording is not believed
        let mut short = before();
        short.duration_ms = 20_000;
        assert!(ClipNote::fill_press(&mut short));
        assert_eq!(short.pressed_at(), None);
    }

    /// A memory as the import leaves it for the clip at `flac` with `note`.
    fn imported(flac: &Path, note: &ClipNote) -> Memory {
        let mut m = Memory::new(
            "01".into(),
            Source {
                kind: "file".into(),
                original_path: Some(flac.to_string_lossy().into_owned()),
                ..Default::default()
            },
        );
        note.apply(&mut m);
        m
    }

    #[test]
    fn a_synced_clips_own_bytes_move_into_its_memorys_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let clips = tmp.path().join("droplet").join("AB12");
        std::fs::create_dir_all(clips.join("raw")).unwrap();
        let raw = clips.join("raw").join("1797767074_7_3_123456.drp");
        std::fs::write(&raw, b"both microphones").unwrap();
        let flac = clips.join("Droplet 2026-12-20 11.44.34.flac");
        let note = ClipNote {
            serial: Some("AB12".into()),
            clip_id: 7,
            start_unix: 1_797_767_074,
            start_estimated: false,
            duration_ms: 30_000,
            press_ms: None,
            boot_id: Some(3),
            boot_ms: Some(123_456),
            raw: "raw/1797767074_7_3_123456.drp".into(),
            raw_sha256: crate::library::sha256_bytes(b"both microphones"),
        };
        let write = |n: &ClipNote| {
            std::fs::write(ClipNote::path_for(&flac), serde_json::to_vec(n).unwrap()).unwrap()
        };
        write(&note);
        let m = imported(&flac, &note);
        let folder = |name: &str| {
            let d = tmp.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            d
        };

        let put = |bytes: &[u8]| std::fs::write(&raw, bytes).unwrap();
        let kept = |dir: &Path| std::fs::read(dir.join(ORIGINAL_FILE)).ok();
        let it = Some(b"both microphones".to_vec());

        // moved: in the memory's folder, and no longer where the sync put it
        let dir = folder("memory");
        assert!(keep_original(&dir, &m).unwrap());
        assert_eq!(kept(&dir), it);
        assert!(!raw.exists(), "the bytes are stored once");
        assert!(!keep_original(&dir, &m).unwrap());
        // a move that was cut off after the copy is finished the next time
        put(b"both microphones");
        assert!(!keep_original(&dir, &m).unwrap());
        assert!(!raw.exists());
        // bytes that are not the ones the note was written for are not the
        // clip's: nothing is written and nothing removed
        put(b"something else");
        assert!(!keep_original(&dir, &m).unwrap());
        let fresh = folder("fresh");
        assert!(!keep_original(&fresh, &m).unwrap());
        assert_eq!((kept(&dir), kept(&fresh)), (it.clone(), None));
        assert!(raw.exists());
        // a file in the folder that is not these bytes is left as it is, and
        // so is the sync's copy
        put(b"both microphones");
        std::fs::write(fresh.join(ORIGINAL_FILE), b"not it").unwrap();
        assert!(!keep_original(&fresh, &m).unwrap());
        assert_eq!(kept(&fresh).as_deref(), Some(&b"not it"[..]));
        assert!(raw.exists());
        std::fs::remove_file(fresh.join(ORIGINAL_FILE)).unwrap();
        // the bytes of another clip that got this clip's name since stay
        let mut other = m.clone();
        other.source.clip_id = Some(8);
        assert!(!keep_original(&fresh, &other).unwrap());
        // so does a file the note points to outside the clip's folder
        let elsewhere = tmp.path().join("elsewhere.drp");
        std::fs::write(&elsewhere, b"both microphones").unwrap();
        write(&ClipNote {
            raw: "../../elsewhere.drp".into(),
            ..note.clone()
        });
        assert!(!keep_original(&fresh, &m).unwrap());
        assert!(elsewhere.exists());
        // and a memory that is no Droplet clip has no original
        write(&note);
        let mut file = m.clone();
        file.source = Source {
            kind: "file".into(),
            original_path: Some(tmp.path().join("talk.flac").to_string_lossy().into()),
            ..Default::default()
        };
        assert!(!keep_original(&fresh, &file).unwrap());
        assert_eq!(kept(&fresh), None);
        assert!(raw.exists());
        assert!(keep_original(&fresh, &m).unwrap());
        assert_eq!(kept(&fresh), it);
        assert!(!raw.exists());
    }

    /// The sync finds a clip from before clips were told apart by their
    /// stamp by its bytes under `raw/`: those are copied and stay.
    #[test]
    fn bytes_the_sync_still_finds_a_clip_by_are_copied_and_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let clips = tmp.path().join("droplet").join("AB12");
        std::fs::create_dir_all(clips.join("raw")).unwrap();
        let raw = clips.join("raw").join("1797767074_7.drp");
        std::fs::write(&raw, b"both microphones").unwrap();
        assert!(ledger_needs(&raw));
        assert!(!ledger_needs(
            &raw.with_file_name("1797767074_7_3_123456.drp")
        ));
        assert!(!ledger_needs(
            &raw.with_file_name("1797767074_7_0123456789ab.drp")
        ));
        let flac = clips.join("Droplet 2026-12-20 11.44.34.flac");
        let note = ClipNote {
            serial: Some("AB12".into()),
            clip_id: 7,
            start_unix: 1_797_767_074,
            start_estimated: false,
            duration_ms: 30_000,
            press_ms: None,
            boot_id: None,
            boot_ms: None,
            raw: "raw/1797767074_7.drp".into(),
            raw_sha256: crate::library::sha256_bytes(b"both microphones"),
        };
        std::fs::write(
            ClipNote::path_for(&flac),
            serde_json::to_vec(&note).unwrap(),
        )
        .unwrap();
        let m = imported(&flac, &note);
        let dir = tmp.path().join("memory");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(keep_original(&dir, &m).unwrap());
        assert_eq!(
            std::fs::read(dir.join(ORIGINAL_FILE)).unwrap(),
            b"both microphones"
        );
        assert!(raw.exists());
        assert!(!keep_original(&dir, &m).unwrap());
        assert!(raw.exists());
    }

    #[test]
    fn a_clip_synced_before_notes_gets_its_bytes_by_the_second_it_started() {
        let tmp = tempfile::tempdir().unwrap();
        let clips = tmp.path().join("droplet");
        std::fs::create_dir_all(clips.join("raw")).unwrap();
        let flac = clips.join("Droplet 2026-12-17 15.41.48.flac");
        std::fs::write(&flac, b"fLaC stereo").unwrap();
        std::fs::write(clips.join("raw").join("1797550908_1.drp"), b"clip one").unwrap();
        std::fs::write(clips.join("raw").join("1797551013_2.drp"), b"clip two").unwrap();
        // a clip named the newer way carries a note, so it is no candidate
        std::fs::write(clips.join("raw").join("1797550908_1_3_500.drp"), b"x").unwrap();
        let mut m = Memory::new(
            "01".into(),
            Source {
                kind: "file".into(),
                original_name: Some("Droplet 2026-12-17 15.41.48.flac".into()),
                original_path: Some(flac.to_string_lossy().into_owned()),
                sha256: Some(crate::library::sha256_bytes(b"fLaC stereo")),
                ..Default::default()
            },
        );
        m.started_at = Some("2026-12-17T23:41:48Z".into());
        let dir = tmp.path().join("memory");
        std::fs::create_dir_all(&dir).unwrap();
        let kept = || std::fs::read(dir.join(ORIGINAL_FILE)).ok();

        // the FLAC there now is not this memory's recording: nothing is taken
        let mut another = m.clone();
        another.source.sha256 = Some("00".into());
        assert!(!keep_original(&dir, &another).unwrap());
        // two clips of that second: Lake does not guess
        let twin = clips.join("raw").join("1797550908_9.drp");
        std::fs::write(&twin, b"clip nine").unwrap();
        assert!(!keep_original(&dir, &m).unwrap());
        assert_eq!(kept(), None);
        std::fs::remove_file(&twin).unwrap();

        assert!(keep_original(&dir, &m).unwrap());
        assert_eq!(kept().as_deref(), Some(&b"clip one"[..]));
        // the sync's old ledger line counts only with these bytes: they stay
        assert!(clips.join("raw").join("1797550908_1.drp").exists());
        assert!(!keep_original(&dir, &m).unwrap());
    }
}
