//! The note Lake writes beside every clip it copies from a Droplet
//! (`<clip>.clip.json` next to `<clip>.flac`): which Droplet, which clip and
//! when it was recorded. The import reads it, so the memory carries the time
//! the clip was recorded (not the time it was imported), its device and
//! where in it the button was pressed.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::memory::{Memory, Source};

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
    /// The device's own bytes, relative to the clip's folder, and their SHA-256.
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
}
