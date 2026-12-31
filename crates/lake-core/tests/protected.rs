//! A protected library (docs/VAULT.md) through the same code as a plain one:
//! import, edits, speakers, searches, trash, export and a rebuilt index, with
//! nothing made from the recording left readable in the library's files.
use std::path::{Path, PathBuf};

use age::secrecy::SecretString;
use anyhow::Result;
use lake_core::engines::{Engines, EnrichInput, Enricher, Enrichment, Transcriber};
use lake_core::speakers::{Diarization, Diarizer, Speakers, Turn, Voice, VoiceBook};
use lake_core::transcript::{Segment, Transcript, Word};
use lake_core::vault::{self, Key, Vault};
use lake_core::{Index, Library};

/// What the recogniser hears in every recording of these tests. None of its
/// words may be readable in a protected library's files.
const SAID: &str = "Remember to buy milk tomorrow. We should call Anna about the gasket.";
/// Each is long enough, or has a character a locked file's header cannot have,
/// that it is never there by chance: a locked file is some 1.7 KB of base64
/// and then bytes that look random, and four letters do turn up in those.
const TELLTALES: &[&str] = &[
    "buy milk",
    "the gasket",
    "call Anna",
    "Remember",
    "Santiago",
    "neighbour",
    "\"milk\"",
    "\"gasket\"",
    "\"Anna\"",
];

struct FakeTranscriber;
impl Transcriber for FakeTranscriber {
    fn id(&self) -> &str {
        "fake"
    }
    fn model(&self) -> &str {
        "fake-model"
    }
    fn transcribe(
        &self,
        _pcm: &[f32],
        _language: Option<&str>,
        progress: &mut dyn FnMut(f32),
    ) -> Result<Transcript> {
        progress(1.0);
        let mut t = Transcript::new("fake", "fake-model");
        t.language = Some("en".into());
        t.segments.push(Segment {
            start_ms: 0,
            end_ms: 1500,
            text: SAID.into(),
            speaker: None,
            speaker_id: None,
            words: vec![Word {
                start_ms: 0,
                end_ms: 400,
                text: "Remember".into(),
                confidence: None,
            }],
        });
        Ok(t)
    }
}

struct FakeDiarizer;
impl Diarizer for FakeDiarizer {
    fn id(&self) -> &str {
        "fake"
    }
    fn model(&self) -> &str {
        "fake-voices"
    }
    fn diarize(&self, _pcm: &[f32], progress: &mut dyn FnMut(f32)) -> Result<Diarization> {
        progress(1.0);
        Ok(Diarization {
            turns: vec![Turn {
                start_ms: 0,
                end_ms: 1500,
                voice: 0,
            }],
            voices: vec![Voice {
                print: vec![0.125, 0.625],
                talk_ms: 1500,
                ..Default::default()
            }],
        })
    }
    fn print(&self, _pcm: &[f32]) -> Result<Vec<f32>> {
        Ok(vec![0.125, 0.625])
    }
}

struct FixedEnricher;
impl Enricher for FixedEnricher {
    fn id(&self) -> &str {
        "fixed"
    }
    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
        Ok(Enrichment {
            title: input
                .transcript
                .text()
                .split('.')
                .next()
                .unwrap_or("")
                .to_string(),
            summary: Some("A short memo about milk.".into()),
            actions: vec!["call Anna about the gasket".into()],
            tags: vec!["memo".into()],
            people: vec!["Anna".into()],
        })
    }
}

/// 1.5 s of a 440 Hz tone at 16 kHz, mono, 16-bit WAV.
fn wav_bytes() -> Vec<u8> {
    let rate = 16_000u32;
    let n = (rate as f32 * 1.5) as usize;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let v = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin() * 0.3;
        pcm.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(&pcm);
    out
}

/// A new library locked with a new key, as a later step's "protect" will
/// leave one: `vault.json` beside `lake.toml`, opened and unlocked.
fn protected_library(root: &Path) -> Result<(Library, Key)> {
    Library::open_or_create(root)?;
    let key = Key::generate();
    let mut vault = Vault::new(&key);
    vault.set_passphrase_at(&key, SecretString::from("a test passphrase"), 4)?;
    vault.save(root)?;
    let lib = Library::open_or_create(root)?;
    assert!(lib.is_protected() && !lib.is_unlocked());
    lib.unlock(key.clone())?;
    assert!(lib.is_unlocked());
    Ok((lib, key))
}

fn import(lib: &Library, index: &Index, wav: &Path) -> Result<lake_core::Memory> {
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: None,
        enricher: &FixedEnricher,
        diarizer: Some(&FakeDiarizer),
        embedder: None,
    };
    lake_core::pipeline::import_file(lib, index, &mut engines, wav, &mut |_| {})
}

/// What the person does after a recording came in. Between this and the
/// import, every one of `TELLTALES` is written somewhere.
fn lived_in(lib: &Library, index: &Index, id: &str, dir: &Path) -> Result<()> {
    lake_core::edit::set_title(lib, index, id, "Lunch with Santiago")?;
    lake_core::edit::name_speaker(lib, index, dir, "S1", "Anna")?;
    lake_core::searches::note(lib, "2026-12-23T10:00:00Z", "milk", &[], &[], true, None)?;
    lake_core::searches::note(lib, "2026-12-23T10:01:00Z", "gasket", &[], &[], true, None)?;
    std::fs::create_dir_all(lib.root.join("notes"))?;
    lake_core::library::write_atomic(&lib.root.join("notes").join("Ideas.md"), SAID.as_bytes())?;
    lake_core::library::write_atomic(&lib.root.join("about-me.md"), b"I am Anna's neighbour.")?;
    Ok(())
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect()
}

fn holds(bytes: &[u8], word: &str) -> bool {
    bytes.windows(word.len()).any(|w| w == word.as_bytes())
}

/// How a plain SQLite file starts.
const PLAIN_INDEX: &[u8] = b"SQLite format 3\0";

/// Every file of the library that is not a model: what stays plain holds
/// nothing that was said, what is made from a recording is a locked file,
/// and the index (with what SQLite keeps beside it while it is open) is
/// locked its own way.
fn assert_nothing_plain(lib: &Library) {
    let mut sealed = 0;
    let index = std::fs::read(lib.index_path()).unwrap();
    assert!(!index.is_empty());
    assert!(!index.starts_with(PLAIN_INDEX), "the index is a plain one");
    for path in files_under(&lib.root) {
        let inside = path.strip_prefix(&lib.root).unwrap();
        let first = inside.components().next().unwrap().as_os_str();
        let name = inside.to_string_lossy();
        // `-shm` is SQLite's table of which page is where while the index is
        // open: nothing of a page is in it, and Windows may not let it be read
        if first == "models" || name == "lake.sqlite-shm" {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let made_from_a_recording = ["memories", "trash", "notes", "learned", "droplet", "inbox"]
            .iter()
            .any(|f| first == *f)
            || ["voices.json", "searches.jsonl", "state.json", "about-me.md"]
                .iter()
                .any(|f| name == *f);
        if made_from_a_recording {
            assert!(vault::is_sealed(&bytes), "{name} is not locked");
            sealed += 1;
        } else {
            assert!(!vault::is_sealed(&bytes), "{name} should stay plain");
        }
        for word in TELLTALES {
            assert!(!holds(&bytes, word), "{name} holds {word} in plain");
        }
        assert!(!bytes.starts_with(b"RIFF"), "{name} is a plain recording");
    }
    assert!(
        sealed >= 5,
        "only {sealed} locked files: did the test write any?"
    );
}

#[test]
fn a_protected_library_works_like_a_plain_one_and_keeps_nothing_plain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (lib, _key) = protected_library(&tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;

    let m = import(&lib, &index, &wav)?;
    assert_eq!(m.title, "Remember to buy milk tomorrow");
    assert_eq!(m.duration_ms, 1500);
    // no router here, so sorting into labels waits, as in a plain library
    for s in lake_core::pipeline::STAGES
        .iter()
        .filter(|s| **s != "route")
    {
        assert!(m.stage_done(s), "stage {s} not done: {:?}", m.stages);
    }
    let dir = lib.find_dir(&m.id).expect("memory dir");
    for f in [
        "source.wav",
        "peaks.json",
        "transcript.json",
        "memory.json",
        "memory.md",
        "speakers.json",
    ] {
        assert!(dir.join(f).exists(), "{f} missing");
    }

    lived_in(&lib, &index, &m.id, &dir)?;

    // a second memory goes to the trash
    let other = tmp.path().join("second.wav");
    let mut second = wav_bytes();
    let last = second.len() - 1;
    second[last] ^= 1; // another recording, so it is not taken for the first
    std::fs::write(&other, second)?;
    let gone = import(&lib, &index, &other)?;
    lake_core::edit::delete(&lib, &index, &gone.id)?;
    assert_eq!(lake_core::trash::list(&lib)?.len(), 1);

    assert_nothing_plain(&lib);

    // and everything reads back as it was written
    let back = Library::read_memory(&dir)?;
    assert_eq!(back.title, "Lunch with Santiago");
    assert_eq!(
        Library::read_transcript(&dir)?.expect("transcript").text(),
        SAID
    );
    let speakers = Speakers::read(&dir)?.expect("speakers");
    assert_eq!(speakers.speakers[0].label, "Anna");
    assert!(VoiceBook::load(&lib.root)?
        .voices
        .iter()
        .any(|v| v.name == "Anna"));
    let searched: Vec<String> = lake_core::searches::list(&lib)?
        .into_iter()
        .map(|e| e.query)
        .collect();
    assert_eq!(searched, ["milk", "gasket"]);
    assert_eq!(
        lake_core::library::read_to_string(&lib.root.join("notes").join("Ideas.md"))?,
        SAID
    );

    // the recording itself: the same hash as the file it came from, so the
    // same file is still known when it is imported again, and the same sound
    let source = Library::source_file(&dir, &back).expect("source");
    let original = lake_core::library::sha256_bytes(&wav_bytes());
    assert_eq!(lake_core::library::sha256_file(&source)?, original);
    assert_eq!(back.source.sha256.as_deref(), Some(original.as_str()));
    let heard = lake_core::library::decode(&source)?;
    let plain = lake_audio::decode_file(&wav)?;
    assert_eq!(heard.sample_rate, plain.sample_rate);
    assert!(heard.channels == plain.channels);
    let again = import(&lib, &index, &wav)?;
    assert_eq!(again.id, m.id, "the same file is the same memory");

    // the index is rebuilt from the locked files
    assert_eq!(index.search("Santiago", 10)?.len(), 1);
    assert_eq!(index.rebuild(&lib)?, 1);
    assert_eq!(index.search("Santiago", 10)?.len(), 1);
    assert_eq!(index.search("remember", 10)?.len(), 1);
    assert_eq!(index.list(10)?[0].title, "Lunch with Santiago");

    // closed, the index is one file with all of it inside
    drop(index);
    assert!(std::fs::metadata(lib.index_path())?.len() > 100_000);
    assert_nothing_plain(&lib);
    Ok(())
}

#[test]
fn what_leaves_a_protected_library_on_purpose_is_plain() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (lib, _key) = protected_library(&tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let out = tmp.path().join("Obsidian");
    let mut cfg = lib.config()?;
    cfg.export.enabled = true;
    cfg.export.path = out.to_string_lossy().into_owned();
    cfg.save(&lib.config_path())?;
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;

    let m = import(&lib, &index, &wav)?;
    assert_eq!(m.exports.len(), 1, "{:?}", m.exports);
    let note = std::fs::read_to_string(&m.exports[0].path)?;
    assert!(note.contains("Remember to buy milk tomorrow."), "{note}");
    let attached: Vec<PathBuf> = files_under(&out)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "wav"))
        .collect();
    assert_eq!(attached.len(), 1, "{attached:?}");
    assert!(
        std::fs::read(&attached[0])? == wav_bytes(),
        "the exported recording is the recording, not its locked file"
    );
    assert_nothing_plain(&lib);
    Ok(())
}

#[test]
fn a_locked_library_gives_nothing_and_loses_nothing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Lake");
    let (lib, key) = protected_library(&root)?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;
    let m = import(&lib, &index, &wav)?;
    let dir = lib.find_dir(&m.id).expect("memory dir");
    let before: Vec<(PathBuf, Vec<u8>)> = files_under(&root.join("memories"))
        .into_iter()
        .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
        .collect();

    lib.lock();
    assert!(lib.is_protected() && !lib.is_unlocked());
    let refused = Index::open(&lib)
        .err()
        .expect("no index of a locked library");
    assert!(
        format!("{refused:#}").contains("this library is locked"),
        "{refused:#}"
    );
    let refused = Library::read_memory(&dir).unwrap_err();
    assert!(
        format!("{refused:#}").contains("this library is locked"),
        "{refused:#}"
    );
    assert!(Library::read_transcript(&dir).is_err());
    assert!(lake_core::library::decode(&dir.join("source.wav")).is_err());
    assert!(lake_core::edit::set_title(&lib, &index, &m.id, "Changed while locked").is_err());
    assert!(
        lake_core::searches::note(&lib, "2026-12-23T10:00:00Z", "milk", &[], &[], true, None)
            .is_err()
    );
    assert!(!lib.root.join("searches.jsonl").exists());
    // nothing was touched by the refused reads and the refused edit
    for (path, bytes) in &before {
        assert!(std::fs::read(path)? == *bytes, "{}", path.display());
    }

    // another key is not this library's; its own opens it again
    assert!(lib.unlock(Key::generate()).is_err());
    assert!(!lib.is_unlocked());
    let vault = lib.vault()?.expect("vault.json");
    assert!(vault
        .unlock_with_passphrase(SecretString::from("not the passphrase"))
        .is_err());
    lib.unlock(vault.unlock_with_passphrase(SecretString::from("a test passphrase"))?)?;
    assert_eq!(Library::read_memory(&dir)?.title, m.title);

    // a second program start: the library is found protected and locked
    lake_core::vault::open::forget(&root);
    let lib = Library::open_or_create(&root)?;
    assert!(lib.is_protected() && !lib.is_unlocked());
    assert!(Library::read_memory(&dir).is_err());
    assert!(Index::open(&lib).is_err());
    lib.unlock(key)?;
    assert_eq!(Library::read_memory(&dir)?.title, m.title);
    assert_eq!(Index::open(&lib)?.search("remember", 10)?.len(), 1);
    Ok(())
}

/// A clip synced from a Droplet has every file of it in its memory's
/// folder: the stereo FLAC and the device's own bytes (both microphones'
/// Opus), which move there from where the sync put them. In a protected
/// library as in a plain one; they go to the trash with the memory, and a
/// memory imported before this gets them too.
#[test]
fn a_droplet_clip_has_the_devices_own_bytes_in_its_folder_plain_or_protected() -> Result<()> {
    use lake_core::clip_note::{keep_original, ClipNote, ORIGINAL_FILE};
    use lake_core::library::{read, sha256_bytes, write_durable};
    for protected in [false, true] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Lake");
        let lib = if protected {
            protected_library(&root)?.0
        } else {
            Library::open_or_create(&root)?
        };
        let index = Index::open(&lib)?;
        // a clip as a sync leaves it: the device's bytes, the FLAC, its note
        let clips = root.join("droplet").join("AB12");
        std::fs::create_dir_all(clips.join("raw"))?;
        let device: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let raw = clips.join("raw").join("1797767074_7_3_123456.drp");
        write_durable(&raw, &device)?;
        let flac = clips.join("Droplet 2026-12-20 11.44.34.flac");
        write_durable(&flac, &wav_bytes())?;
        let note = ClipNote {
            serial: Some("AB12".into()),
            clip_id: 7,
            start_unix: 1_797_767_074,
            start_estimated: false,
            duration_ms: 1_500,
            press_ms: None,
            boot_id: Some(3),
            boot_ms: Some(123_456),
            raw: "raw/1797767074_7_3_123456.drp".into(),
            raw_sha256: sha256_bytes(&device),
        };
        write_durable(&ClipNote::path_for(&flac), &serde_json::to_vec(&note)?)?;

        let m = import(&lib, &index, &flac)?;
        let dir = lib.find_dir(&m.id).expect("memory dir");
        let original = dir.join(ORIGINAL_FILE);
        assert!(dir.join("source.flac").is_file(), "protected: {protected}");
        assert!(read(&original)? == device, "protected: {protected}");
        assert_eq!(vault::is_sealed(&std::fs::read(&original)?), protected);
        assert!(!raw.exists(), "the device's bytes are stored once");

        // a memory from before Lake did this, its bytes still where the sync
        // put them, gets them moved when it is next looked at
        std::fs::remove_file(&original)?;
        write_durable(&raw, &device)?;
        assert!(keep_original(&dir, &m)?);
        assert!(read(&original)? == device);
        assert_eq!(vault::is_sealed(&std::fs::read(&original)?), protected);
        assert!(!raw.exists());
        assert!(!keep_original(&dir, &m)?);

        // deleted, the sync's files go and the folder in the trash is whole
        lake_core::edit::delete(&lib, &index, &m.id)?;
        assert!(!flac.exists() && !ClipNote::path_for(&flac).exists());
        let kept = root.join("trash").join(dir.file_name().unwrap());
        assert!(read(&kept.join(ORIGINAL_FILE))? == device);
        assert!(kept.join("source.flac").is_file());
        if protected {
            assert_nothing_plain(&lib);
        }
    }
    Ok(())
}

/// What must not be lost (the copy of a clip that is then removed from a
/// Droplet) is written locked, flushed, and read back through the key.
#[test]
fn what_must_not_be_lost_is_written_locked_and_read_back() -> Result<()> {
    use lake_core::library::{append_durable, read, write_durable};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Lake");
    let (lib, key) = protected_library(&root)?;
    let dir = root.join("droplet").join("AB12");
    std::fs::create_dir_all(dir.join("raw"))?;
    let clip: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let raw = dir.join("raw").join("1_1.drp");
    write_durable(&raw, &clip)?;
    assert!(vault::is_sealed(&std::fs::read(&raw)?));
    assert!(read(&raw)? == clip);
    let ledger = dir.join("synced.txt");
    append_durable(&ledger, b"v2 1 1 200000 7 60000\n")?;
    append_durable(&ledger, b"v2 2 2 100 7 90000\n")?;
    assert!(vault::is_sealed(&std::fs::read(&ledger)?));
    assert_eq!(
        read(&ledger)?,
        b"v2 1 1 200000 7 60000\nv2 2 2 100 7 90000\n"
    );
    let left: Vec<PathBuf> = files_under(&dir);
    assert_eq!(left.len(), 2, "no temporary file is left: {left:?}");

    // locked: neither is written, and what is there stays as it is
    let before = (std::fs::read(&raw)?, std::fs::read(&ledger)?);
    lib.lock();
    assert!(write_durable(&raw, b"other").is_err());
    assert!(write_durable(&dir.join("raw").join("2_2.drp"), &clip).is_err());
    assert!(append_durable(&ledger, b"v2 3 3 100 7 99000\n").is_err());
    assert!(before == (std::fs::read(&raw)?, std::fs::read(&ledger)?));
    assert_eq!(files_under(&dir).len(), 2);
    lib.unlock(key)?;
    assert!(read(&raw)? == clip);

    // and in a plain library the file is the bytes that were given
    let plain = tmp.path().join("Plain").join("droplet");
    std::fs::create_dir_all(&plain)?;
    Library::open_or_create(tmp.path().join("Plain"))?;
    write_durable(&plain.join("1_1.drp"), &clip)?;
    assert!(std::fs::read(plain.join("1_1.drp"))? == clip);
    append_durable(&plain.join("synced.txt"), b"1 1\n")?;
    append_durable(&plain.join("synced.txt"), b"2 2\n")?;
    assert_eq!(std::fs::read(plain.join("synced.txt"))?, b"1 1\n2 2\n");
    assert_eq!(files_under(&plain).len(), 2);
    Ok(())
}

/// The index of a library that was plain until now: locked with everything
/// it held (what was found in recordings, the event log, what the person
/// corrected), and made plain again the same way.
#[test]
fn a_plain_index_is_locked_and_unlocked_with_all_it_held() -> Result<()> {
    use lake_core::index::{lock_file, unlock_file};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Lake");
    let lib = Library::open_or_create(&root)?;
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;
    let (id, events, last) = {
        let index = Index::open(&lib)?;
        let m = import(&lib, &index, &wav)?;
        lake_core::edit::set_title(&lib, &index, &m.id, "Lunch with Santiago")?;
        index.set_cursor("a-plugin", 3)?;
        assert!(index.has_correction(&m.id, "title")?);
        let events = index.events_after(0, 1000)?;
        assert!(events.len() >= 3, "{events:?}");
        (m.id, events, index.last_event_seq()?)
    };
    let path = lib.index_path();
    let plain = std::fs::read(&path)?;
    assert!(plain.starts_with(PLAIN_INDEX));
    assert!(holds(&plain, "Santiago"));

    // the library becomes a protected one; its index is not yet
    let key = Key::generate();
    Vault::new(&key).save(&root)?;
    let lib = Library::open_or_create(&root)?;
    lib.unlock(key.clone())?;
    let refused = Index::open(&lib).err().expect("a plain index is not read");
    assert!(
        format!("{refused:#}").contains("is not locked"),
        "{refused:#}"
    );
    assert!(std::fs::read(&path)? == plain, "and not touched");

    lock_file(&path, &key)?;
    for beside in ["lake.sqlite.new", "lake.sqlite-wal", "lake.sqlite-shm"] {
        assert!(!root.join(beside).exists(), "{beside} left behind");
    }
    let locked = std::fs::read(&path)?;
    assert!(!locked.starts_with(PLAIN_INDEX));
    for word in TELLTALES {
        assert!(!holds(&locked, word), "the locked index holds \"{word}\"");
    }
    {
        let index = Index::open(&lib)?;
        assert_eq!(index.list(10)?[0].title, "Lunch with Santiago");
        assert_eq!(index.search("Santiago", 10)?.len(), 1);
        assert_eq!(index.search("remember", 10)?.len(), 1);
        assert!(index.has_correction(&id, "title")?);
        assert_eq!(index.cursor("a-plugin")?, 3);
        assert_eq!(index.events_after(0, 1000)?, events);
        assert_eq!(index.last_event_seq()?, last);
        // and it goes on working: a second recording is found too
        let other = tmp.path().join("second.wav");
        let mut second = wav_bytes();
        let end = second.len() - 1;
        second[end] ^= 1;
        std::fs::write(&other, second)?;
        import(&lib, &index, &other)?;
        assert_eq!(index.search("remember", 10)?.len(), 2);
        assert!(
            index.last_event_seq()? > last,
            "event numbers go on from where they were"
        );
    }
    // asked again, there is nothing to do; with another key it says so
    let again = std::fs::read(&path)?;
    lock_file(&path, &key)?;
    assert!(std::fs::read(&path)? == again);
    assert!(lock_file(&path, &Key::generate()).is_err());
    assert!(unlock_file(&path, &Key::generate()).is_err());
    assert!(
        std::fs::read(&path)? == again,
        "a wrong key changes nothing"
    );
    assert!(
        Index::open_path(&path).is_err(),
        "a locked index is not taken for a plain one"
    );

    // and back
    unlock_file(&path, &key)?;
    assert!(std::fs::read(&path)?.starts_with(PLAIN_INDEX));
    unlock_file(&path, &key)?;
    let index = Index::open_path(&path)?;
    assert_eq!(index.search("Santiago", 10)?.len(), 1);
    assert_eq!(index.search("remember", 10)?.len(), 2);
    assert!(index.has_correction(&id, "title")?);
    assert_eq!(index.cursor("a-plugin")?, 3);
    assert_eq!(index.events_after(0, 1000)?[..events.len()], events[..]);
    Ok(())
}

#[test]
fn a_plain_library_is_written_as_it_always_was() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    assert!(!lib.is_protected() && lib.is_unlocked());
    assert!(lib.vault()?.is_none());
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;
    let m = import(&lib, &index, &wav)?;
    let dir = lib.find_dir(&m.id).expect("memory dir");
    lived_in(&lib, &index, &m.id, &dir)?;
    // every word the other tests look for in a protected library is here to
    // be found, so not finding one there means something
    let mut found = vec![false; TELLTALES.len()];
    for path in files_under(&lib.root) {
        let bytes = std::fs::read(&path)?;
        assert!(!vault::is_sealed(&bytes), "{}", path.display());
        // the index repeats what the files say; the files are what is asked
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with("lake.sqlite") {
            continue;
        }
        for (word, found) in TELLTALES.iter().zip(&mut found) {
            *found |= holds(&bytes, word);
        }
    }
    for (word, found) in TELLTALES.iter().zip(&found) {
        assert!(found, "\"{word}\" is in no file of a plain library");
    }
    assert!(std::fs::read(lib.index_path())?.starts_with(PLAIN_INDEX));
    assert!(std::fs::read(dir.join("source.wav"))? == wav_bytes());
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("memory.json"))?)?;
    assert_eq!(json["title"], "Lunch with Santiago");
    assert!(std::fs::read_to_string(dir.join("memory.md"))?.contains("buy milk"));
    assert!(std::fs::read_to_string(lib.root.join("searches.jsonl"))?.contains("\"milk\""));
    Ok(())
}

// Turning protection on and off (`vault::switch`).

/// A plain library that has been lived in: two memories (one in the trash),
/// a named speaker, searches, notes, a Droplet's copy and a recording that
/// was never imported.
fn plain_library(tmp: &Path) -> Result<Library> {
    let lib = Library::open_or_create(tmp.join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;
    let m = import(&lib, &index, &wav)?;
    let dir = lib.find_dir(&m.id).expect("memory dir");
    lived_in(&lib, &index, &m.id, &dir)?;
    let other = tmp.join("second.wav");
    let mut second = wav_bytes();
    let last = second.len() - 1;
    second[last] ^= 1;
    std::fs::write(&other, second)?;
    let gone = import(&lib, &index, &other)?;
    lake_core::edit::delete(&lib, &index, &gone.id)?;
    let droplet = lib.root.join("droplet").join("D1");
    std::fs::create_dir_all(&droplet)?;
    // longer than one of the pieces a file is locked in
    let long: Vec<u8> = (0..150_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    std::fs::write(droplet.join("Droplet 2026-12-20 11.44.34.flac"), long)?;
    std::fs::write(droplet.join("synced.txt"), "")?;
    std::fs::create_dir_all(lib.root.join("inbox"))?;
    std::fs::write(lib.root.join("inbox").join("recording.wav"), wav_bytes())?;
    Ok(lib)
}

/// The files where a protected library keeps locked ones, by their path in
/// the library, each with its bytes as they are on the disk.
fn on_disk(lib: &Library) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut all = std::collections::BTreeMap::new();
    for path in files_under(&lib.root) {
        let inside = path.strip_prefix(&lib.root).unwrap().to_path_buf();
        let first = inside.components().next().unwrap().as_os_str().to_owned();
        let top = inside.to_string_lossy().into_owned();
        if ["memories", "trash", "notes", "learned", "droplet", "inbox"]
            .iter()
            .any(|f| first == *f)
            || ["voices.json", "searches.jsonl", "state.json", "about-me.md"]
                .iter()
                .any(|f| top == *f)
        {
            all.insert(inside, std::fs::read(&path).unwrap());
        }
    }
    all
}

/// The same files as Lake reads them: a locked one unlocked.
fn as_read(lib: &Library) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    on_disk(lib)
        .into_keys()
        .map(|inside| {
            let bytes = lake_core::library::read(&lib.root.join(&inside)).unwrap();
            (inside, bytes)
        })
        .collect()
}

fn changed_at(lib: &Library) -> std::collections::BTreeMap<PathBuf, std::time::SystemTime> {
    on_disk(lib)
        .into_keys()
        .map(|inside| {
            let at = std::fs::metadata(lib.root.join(&inside))
                .and_then(|m| m.modified())
                .unwrap();
            (inside, at)
        })
        .collect()
}

fn test_vault(key: &Key) -> Result<Vault> {
    let mut vault = Vault::new(key);
    vault.set_passphrase_at(key, SecretString::from("a test passphrase"), 4)?;
    Ok(vault)
}

/// A program that starts now and finds the library as it is on the disk.
fn start_again(lib: &Library) -> Result<Library> {
    vault::open::forget(&lib.root);
    Library::open_or_create(&lib.root)
}

#[test]
fn a_library_is_protected_and_made_plain_again_with_every_file_as_it_was() -> Result<()> {
    use lake_core::vault::switch;
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    // a link is nobody's file to lock (links as Unix has them; the file
    // outside the library is looked at on every system)
    std::fs::write(tmp.path().join("elsewhere.md"), "kept elsewhere")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        tmp.path().join("elsewhere.md"),
        lib.root.join("notes").join("link.md"),
    )?;
    let before = on_disk(&lib);
    let times = changed_at(&lib);
    assert!(before.len() >= 15, "{:?}", before.keys());
    let index_before = {
        let index = Index::open(&lib)?;
        (index.events_after(0, 1000)?, index.list(10)?.len())
    };

    let key = Key::generate();
    let mut seen = Vec::new();
    let report = switch::turn_on(&lib, &key, test_vault(&key)?, &mut |step| {
        seen.push((step.done, step.of));
        true
    })?;
    assert_eq!(report.changed, before.len());
    assert_eq!(report.already, 0);
    assert_eq!(
        report.bytes,
        before.values().map(|b| b.len() as u64).sum::<u64>()
    );
    assert_eq!(seen.len(), before.len());
    assert_eq!(seen.last(), Some(&(before.len(), before.len())));
    if cfg!(unix) {
        assert_eq!(report.left, [lib.root.join("notes").join("link.md")]);
    }

    // what a Lake that starts now finds
    let lib = start_again(&lib)?;
    assert!(lib.is_protected() && !lib.is_unlocked());
    let vault = lib.vault()?.expect("vault.json");
    assert_eq!(vault.state, None);
    assert_eq!(lib.config()?.library.format, 2);
    lib.unlock(vault.unlock_with_passphrase(SecretString::from("a test passphrase"))?)?;
    assert_eq!(as_read(&lib), before, "every file holds what it held");
    assert_eq!(
        changed_at(&lib),
        times,
        "and says it was last changed when it was"
    );
    {
        let index = Index::open(&lib)?;
        assert_nothing_plain(&lib);
        assert_eq!(index.events_after(0, 1000)?, index_before.0);
        assert_eq!(index.list(10)?.len(), index_before.1);
        assert_eq!(index.search("Santiago", 10)?.len(), 1);
    }
    assert!(!lib.root.join("lake.sqlite.new").exists());
    assert!(files_under(&lib.root)
        .iter()
        .all(|p| p.extension().is_none_or(|e| e != "tmp")));
    #[cfg(unix)]
    assert!(lib.root.join("notes").join("link.md").is_symlink());
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("elsewhere.md"))?,
        "kept elsewhere"
    );

    // every locked file reads to its end, and asking again changes nothing
    let checked = switch::check(&lib, &key, &mut |_| true)?;
    assert_eq!((checked.changed, checked.already), (0, before.len()));
    let locked = on_disk(&lib);
    let again = switch::turn_on(&lib, &key, Vault::new(&key), &mut |_| true)?;
    assert_eq!((again.changed, again.already), (0, before.len()));
    assert_eq!(on_disk(&lib), locked);
    assert_eq!(lib.vault()?.expect("vault.json").id, vault.id);

    // and back
    let report = switch::turn_off(&lib, &key, &mut |_| true)?;
    assert_eq!((report.changed, report.already), (before.len(), 0));
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected());
    assert!(lib.vault()?.is_none());
    assert_eq!(lib.config()?.library.format, 1);
    assert_eq!(on_disk(&lib), before, "byte for byte what it was");
    assert_eq!(changed_at(&lib), times);
    let index = Index::open(&lib)?;
    assert!(std::fs::read(lib.index_path())?.starts_with(PLAIN_INDEX));
    assert_eq!(index.events_after(0, 1000)?, index_before.0);
    assert_eq!(index.search("Santiago", 10)?.len(), 1);
    Ok(())
}

#[test]
fn stopped_halfway_a_library_still_reads_and_goes_on_or_back() -> Result<()> {
    use lake_core::vault::switch::{self, Stopped};
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    let before = on_disk(&lib);
    let locked_now = |lib: &Library| {
        on_disk(lib)
            .values()
            .filter(|b| vault::is_sealed(b))
            .count()
    };

    // the plug is pulled after the third file
    let key = Key::generate();
    let vault = test_vault(&key)?;
    let stopped =
        switch::turn_on(&lib, &key, vault.clone(), &mut |step| step.done < 3).unwrap_err();
    assert!(stopped.is::<Stopped>(), "{stopped:#}");
    assert_eq!(locked_now(&lib), 3);
    let lib = start_again(&lib)?;
    assert!(lib.is_protected());
    let found = lib.vault()?.expect("vault.json");
    assert_eq!(found.state.as_deref(), Some(switch::TURNING_ON));
    assert_eq!(lib.config()?.library.format, 2);
    lib.unlock(found.unlock_with_passphrase(SecretString::from("a test passphrase"))?)?;
    assert_eq!(as_read(&lib), before, "locked or not yet, every file reads");
    let refused = Index::open(&lib).err().expect("the index is plain still");
    assert!(
        format!("{refused:#}").contains("is not locked"),
        "{refused:#}"
    );

    // going on
    let report = switch::turn_on(&lib, &key, Vault::new(&key), &mut |_| true)?;
    assert_eq!((report.changed, report.already), (before.len() - 3, 3));
    let lib = start_again(&lib)?;
    let found = lib.vault()?.expect("vault.json");
    assert_eq!((found.state, found.id), (None, vault.id.clone()));
    lib.unlock(key.clone())?;
    assert_eq!(locked_now(&lib), before.len());
    assert_eq!(as_read(&lib), before);
    drop(Index::open(&lib)?);

    // the same on the way back, and no turning on in the middle of it
    let stopped = switch::turn_off(&lib, &key, &mut |step| step.done < 2).unwrap_err();
    assert!(stopped.is::<Stopped>(), "{stopped:#}");
    assert_eq!(locked_now(&lib), before.len() - 2);
    let lib = start_again(&lib)?;
    assert_eq!(
        lib.vault()?.expect("vault.json").state.as_deref(),
        Some(switch::TURNING_OFF)
    );
    lib.unlock(key.clone())?;
    assert_eq!(as_read(&lib), before);
    let refused = switch::turn_on(&lib, &key, Vault::new(&key), &mut |_| true).unwrap_err();
    assert!(
        format!("{refused:#}").contains("being turned off"),
        "{refused:#}"
    );
    let report = switch::turn_off(&lib, &key, &mut |_| true)?;
    assert_eq!((report.changed, report.already), (before.len() - 2, 2));
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected());
    assert_eq!(on_disk(&lib), before);
    assert_eq!(Index::open(&lib)?.search("Santiago", 10)?.len(), 1);

    // and a turning on that was stopped can be taken back instead
    let key = Key::generate();
    let stopped = switch::turn_on(&lib, &key, test_vault(&key)?, &mut |step| step.done < 5);
    assert!(stopped.unwrap_err().is::<Stopped>());
    assert_eq!(locked_now(&lib), 5);
    let report = switch::turn_off(&lib, &key, &mut |_| true)?;
    assert_eq!(report.changed, 5);
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected() && lib.vault()?.is_none());
    assert_eq!(lib.config()?.library.format, 1);
    assert_eq!(on_disk(&lib), before);
    assert_eq!(Index::open(&lib)?.search("Santiago", 10)?.len(), 1);
    Ok(())
}

/// A Lake that is killed while it locks or unlocks a file leaves the copy it
/// was making beside the file, half made. The run that goes on, or takes it
/// back, finds that copy as a file of its own.
#[test]
fn a_half_made_copy_left_beside_a_file_stops_neither_way() -> Result<()> {
    use lake_core::vault::switch::{self, Stopped};
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    let before = on_disk(&lib);
    let flac = lib
        .root
        .join("droplet")
        .join("D1")
        .join("Droplet 2026-12-20 11.44.34.flac");
    let copy = flac.with_extension("flac.tmp");
    let whole = std::fs::read(&flac)?;
    let key = Key::generate();
    // as far as the lock got: the first of the file's pieces and some more
    let half_locked = key.lock().seal(&whole)?[..70_000].to_vec();

    // killed while it locked the recording; then it goes on
    std::fs::write(&copy, &half_locked)?;
    let report = switch::turn_on(&lib, &key, test_vault(&key)?, &mut |_| true)?;
    assert_eq!(report.changed, before.len());
    assert!(!copy.exists());
    switch::check(&lib, &key, &mut |_| true)?;
    assert_eq!(as_read(&lib), before);

    // killed while it unlocked the recording; then it goes on
    std::fs::write(&copy, &whole[..70_000])?;
    let report = switch::turn_off(&lib, &key, &mut |_| true)?;
    assert_eq!(report.changed, before.len());
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected() && !copy.exists());
    assert_eq!(on_disk(&lib), before);

    // killed while it locked the recording, which is plain still; then it
    // is taken back: the copy is a locked file that cannot be read to its
    // end, and it is the only thing that goes
    let key = Key::generate();
    let half_locked = key.lock().seal(&whole)?[..70_000].to_vec();
    let stopped = switch::turn_on(&lib, &key, test_vault(&key)?, &mut |step| step.done < 1);
    assert!(stopped.unwrap_err().is::<Stopped>());
    assert_eq!(std::fs::read(&flac)?, whole, "not locked yet");
    std::fs::write(&copy, &half_locked)?;
    switch::turn_off(&lib, &key, &mut |_| true)?;
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected() && !copy.exists());
    assert_eq!(on_disk(&lib), before);
    Ok(())
}

#[test]
fn a_locked_file_that_is_damaged_keeps_the_library_protected() -> Result<()> {
    use lake_core::vault::switch::{self, Damaged};
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    let before = on_disk(&lib);
    let key = Key::generate();
    switch::turn_on(&lib, &key, test_vault(&key)?, &mut |_| true)?;
    let locked = on_disk(&lib);

    // only the library's own key turns it off, and no second key locks it
    let other = Key::generate();
    assert!(switch::turn_off(&lib, &other, &mut |_| true).is_err());
    assert!(switch::turn_on(&lib, &other, Vault::new(&other), &mut |_| true).is_err());
    assert_eq!(on_disk(&lib), locked);
    assert_eq!(lib.vault()?.expect("vault.json").state, None);

    // a disk error: one bit of one file, and another file cut short
    let flac = lib
        .root
        .join("droplet")
        .join("D1")
        .join("Droplet 2026-12-20 11.44.34.flac");
    let note = lib.root.join("notes").join("Ideas.md");
    let (whole_flac, whole_note) = (std::fs::read(&flac)?, std::fs::read(&note)?);
    let mut bad = whole_flac.clone();
    let at = bad.len() - 70_000;
    bad[at] ^= 1;
    std::fs::write(&flac, &bad)?;
    std::fs::write(&note, &whole_note[..whole_note.len() - 5])?;
    assert!(switch::check(&lib, &key, &mut |_| true).is_err());

    let refused = switch::turn_off(&lib, &key, &mut |_| true).unwrap_err();
    let damaged = refused.downcast_ref::<Damaged>().expect("the reason");
    assert_eq!(damaged.0, [flac.clone(), note.clone()]);
    // those two are as they were found, nothing else is lost, and the
    // library is still one that the key opens
    assert_eq!(std::fs::read(&flac)?, bad);
    assert_eq!(std::fs::read(&note)?.len(), whole_note.len() - 5);
    let lib = start_again(&lib)?;
    assert_eq!(
        lib.vault()?.expect("vault.json").state.as_deref(),
        Some(switch::TURNING_OFF)
    );
    lib.unlock(key.clone())?;
    assert!(lake_core::library::read(&flac).is_err());
    for inside in before.keys() {
        let path = lib.root.join(inside);
        if path != flac && path != note {
            let bytes = lake_core::library::read(&path)?;
            assert!(bytes == before[inside], "{}", inside.display());
        }
    }
    assert!(files_under(&lib.root)
        .iter()
        .all(|p| p.extension().is_none_or(|e| e != "tmp")));

    // the two files come back from a backup, and it finishes
    std::fs::write(&flac, &whole_flac)?;
    std::fs::write(&note, &whole_note)?;
    switch::turn_off(&lib, &key, &mut |_| true)?;
    let lib = start_again(&lib)?;
    assert!(!lib.is_protected());
    assert_eq!(on_disk(&lib), before);
    Ok(())
}

/// The app's player keeps a plain copy of a recording it played, outside
/// the library. Protecting the library removes its copies and no others.
#[test]
fn the_players_plain_copies_go_when_a_library_is_protected() -> Result<()> {
    use lake_core::vault::switch;
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    let (kept, deleted) = {
        let index = Index::open(&lib)?;
        (
            index.list(10)?[0].id.clone(),
            lake_core::trash::list(&lib)?[0].id.clone(),
        )
    };
    let cache = tmp.path().join("cache").join("playback");
    std::fs::create_dir_all(&cache)?;
    let copy = |id: &str| cache.join(format!("{id}.wav"));
    for id in [kept.as_str(), deleted.as_str(), "01ANOTHERLIBRARYSMEMORY"] {
        std::fs::write(copy(id), wav_bytes())?;
    }

    let key = Key::generate();
    let report = switch::turn_on_from(&lib, &key, test_vault(&key)?, Some(&cache), &mut |_| true)?;
    assert_eq!(report.copies, 2);
    assert!(!copy(&kept).exists() && !copy(&deleted).exists());
    assert!(copy("01ANOTHERLIBRARYSMEMORY").exists());
    assert_eq!(lib.vault()?.expect("vault.json").state, None);
    // asked again there are none left, and no cache folder is no trouble
    let again = switch::turn_on_from(&lib, &key, Vault::new(&key), Some(&cache), &mut |_| true)?;
    assert_eq!(again.copies, 0);
    let nowhere = tmp.path().join("no-such-folder");
    switch::turn_on_from(&lib, &key, Vault::new(&key), Some(&nowhere), &mut |_| true)?;
    switch::turn_on_from(&lib, &key, Vault::new(&key), None, &mut |_| true)?;
    Ok(())
}

#[test]
fn a_file_locked_with_somebody_elses_key_is_left_alone() -> Result<()> {
    use lake_core::vault::switch;
    let tmp = tempfile::tempdir()?;
    let lib = plain_library(tmp.path())?;
    let theirs = lib.root.join("notes").join("from-a-friend.age");
    let sealed = Key::generate().lock().seal(b"not for this library")?;
    std::fs::write(&theirs, &sealed)?;
    let n = on_disk(&lib).len();

    let key = Key::generate();
    let report = switch::turn_on(&lib, &key, test_vault(&key)?, &mut |_| true)?;
    assert_eq!((report.changed, report.already), (n - 1, 0));
    assert_eq!(report.left, std::slice::from_ref(&theirs));
    assert_eq!(std::fs::read(&theirs)?, sealed);
    let report = switch::turn_off(&lib, &key, &mut |_| true)?;
    assert_eq!(report.changed, n - 1);
    assert_eq!(report.left, std::slice::from_ref(&theirs));
    assert_eq!(std::fs::read(&theirs)?, sealed);
    assert!(!start_again(&lib)?.is_protected());
    Ok(())
}

/// A hook reads a memory's files and may write beside them. In a protected
/// library those are locked files, so the hook runs on a plain copy of the
/// memory's folder that Lake makes outside the library: it reads what it
/// read in a plain library, what it writes ends up in the library locked,
/// and the copy is gone when it has run. (The hook here is a shell script.)
#[cfg(unix)]
#[test]
fn a_hook_does_in_a_protected_library_what_it_does_in_a_plain_one() -> Result<()> {
    use lake_core::vault::switch;
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let out = tmp.path().join("out");
    std::fs::create_dir(&out)?;
    let hook = lib.hooks_dir().join("on-memory").join("10-mark.sh");
    // what it was told, where it ran, what it could read; then it writes a
    // file of its own, adds to the note and spoils its copy of the recording
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ncat > '{out}/told.json'\npwd > '{out}/where'\n\
             cp transcript.json '{out}/transcript.json'\n\
             head -c 4 \"$(ls source.*)\" > '{out}/recording'\n\
             echo \"$LAKE_MEMORY_DIR\" > '{out}/dir'\n\
             mkdir -p made && echo mine > made/extra.txt\n\
             echo mine >> memory.md\n\
             echo spoiled > \"$(ls source.*)\"\n\
             printf '%s' '{{\"tags\":[\"from-hook\"]}}'\n",
            out = out.display()
        ),
    )?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    let seen = |name: &str| std::fs::read_to_string(out.join(name)).map(|s| s.trim().to_string());
    let hooks_ran = |index: &Index| {
        index
            .events_of(lake_core::events::HOOK_RAN, 100)
            .map(|e| e.len())
    };

    // a plain library: the hook runs in the memory's own folder
    let wav = tmp.path().join("memo.wav");
    std::fs::write(&wav, wav_bytes())?;
    let note_in_plain = {
        let index = Index::open(&lib)?;
        let m = import(&lib, &index, &wav)?;
        let dir = lib.find_dir(&m.id).expect("memory dir");
        assert_eq!(seen("where")?, dir.display().to_string());
        assert!(m.tags.iter().any(|t| t == "from-hook"), "{:?}", m.tags);
        assert_eq!(
            std::fs::read_to_string(dir.join("made/extra.txt"))?,
            "mine\n"
        );
        std::fs::read_to_string(dir.join("memory.md"))?.contains("mine")
    };

    let key = Key::generate();
    switch::turn_on(&lib, &key, test_vault(&key)?, &mut |_| true)?;
    let index = Index::open(&lib)?;
    let other = tmp.path().join("second.wav");
    let mut second = wav_bytes();
    let last = second.len() - 1;
    second[last] ^= 1;
    std::fs::write(&other, &second)?;
    let m = import(&lib, &index, &other)?;
    let dir = lib.find_dir(&m.id).expect("memory dir");

    // it ran, was told about a folder outside the library, and ran there
    assert_eq!(hooks_ran(&index)?, 2);
    assert_eq!(m.runs.len(), 1, "{:?}", m.runs);
    assert!(m.runs.values().all(|run| run.ok), "{:?}", m.runs);
    let told: serde_json::Value = serde_json::from_str(&seen("told.json")?)?;
    let copy = PathBuf::from(told["memory_dir"].as_str().expect("memory_dir"));
    assert!(!copy.starts_with(&lib.root), "{}", copy.display());
    assert_eq!(copy.file_name(), dir.file_name());
    assert_eq!(seen("where")?, copy.display().to_string());
    assert_eq!(seen("dir")?, copy.display().to_string());
    assert_eq!(told["library"], lib.root.display().to_string());
    for file in ["memory_json", "transcript_json", "memory_md", "source"] {
        let path = PathBuf::from(told["files"][file].as_str().expect(file));
        assert!(path.starts_with(&copy), "{file}: {}", path.display());
    }
    // what it read there was readable
    let transcript: Transcript = serde_json::from_str(&seen("transcript.json")?)?;
    assert!(transcript.text().contains("buy milk"));
    assert_eq!(seen("recording")?, "RIFF");

    // its answer is merged, and what it wrote is in the library, locked
    assert!(m.tags.iter().any(|t| t == "from-hook"), "{:?}", m.tags);
    assert_eq!(
        lake_core::library::read_to_string(&dir.join("made/extra.txt"))?,
        "mine\n"
    );
    let note = lake_core::library::read_to_string(&dir.join("memory.md"))?;
    assert!(note.contains("buy milk"));
    assert_eq!(
        note.contains("mine"),
        note_in_plain,
        "as in a plain library"
    );
    // the recording is never altered, whatever was done to the copy
    let source = Library::source_file(&dir, &m).expect("the recording");
    assert_eq!(lake_core::library::read(&source)?, second);
    // nothing readable stays: not in the library, not where the hook ran
    assert_nothing_plain(&lib);
    assert!(!copy.exists(), "{} is still there", copy.display());
    assert!(!copy.parent().expect("the run's folder").exists());

    // a locked library starts nothing: the hook is noted as failed
    lib.lock();
    let m2 = Library::read_memory(&dir);
    assert!(m2.is_err(), "nothing is read while it is locked");
    let results = lake_core::hooks::run(
        &lib,
        "on-memory",
        &dir,
        &m,
        std::time::Duration::from_secs(5),
    );
    assert_eq!(results.len(), 1);
    assert!(
        results[0].stderr.contains("the library is locked"),
        "{:?}",
        results[0]
    );
    Ok(())
}

/// Samples that never repeat within a locked piece, so a part of them is
/// found only where it was written.
fn take_samples(n: usize) -> Vec<i16> {
    (0..n)
        .map(|i| ((i as u32).wrapping_mul(2_654_435_761) >> 16) as i16)
        .collect()
}

/// The WAV file Lake's recorder writes for `samples` into a plain library.
fn plain_take(tmp: &Path, samples: &[i16]) -> Vec<u8> {
    let path = tmp.join("plain take.wav");
    let mut w = lake_audio::capture::WavWriter::create(&path, 48_000).unwrap();
    w.write(samples).unwrap();
    w.finish().unwrap();
    std::fs::read(&path).unwrap()
}

#[test]
fn a_take_is_locked_as_it_is_recorded_and_ends_as_the_file_a_plain_library_gets() -> Result<()> {
    use lake_audio::capture::WavWriter;
    let tmp = tempfile::tempdir()?;
    let (lib, _key) = protected_library(&tmp.path().join("Lake"))?;
    let path = lib.root.join("inbox").join("Recording.wav");
    // 6 s at 48 kHz: several locked pieces
    let samples = take_samples(288_000);
    let want = plain_take(tmp.path(), &samples);

    let sink = lake_core::library::take_sink(&path)?.expect("a locking writer");
    let mut take = WavWriter::into_sink(sink, 48_000)?;
    for (i, part) in samples.chunks(4800).enumerate() {
        take.write(part)?;
        if i == 30 {
            // while it is being recorded: a locked file, with no sound readable in it
            let so_far = std::fs::read(&path)?;
            assert!(vault::is_sealed(&so_far) && so_far.len() > 128 * 1024);
            assert!(!holds(&so_far, "RIFF") && !holds(&so_far, "WAVEfmt"));
            assert!(!so_far.windows(64).any(|w| w == &want[1044..1108]));
        }
    }
    assert_eq!(take.finish()?, 288_000);
    // written, its header still says zero: ending it sets the sizes
    assert_ne!(lake_core::library::read(&path)?, want);
    assert_eq!(lake_core::library::finish_take(&path)?, Some(288_000));
    assert!(lake_core::library::read(&path)? == want);
    assert!(vault::is_sealed(&std::fs::read(&path)?));
    assert_eq!(lake_core::library::decode(&path)?.frames(), 288_000);
    // ending it twice writes nothing
    let written = std::fs::read(&path)?;
    assert_eq!(lake_core::library::finish_take(&path)?, Some(288_000));
    assert!(std::fs::read(&path)? == written);
    assert_eq!(files_under(&lib.root.join("inbox")), vec![path.clone()]);

    // while the library is locked no take is started, and none is ended
    lib.lock();
    assert!(lake_core::library::take_sink(&lib.root.join("inbox").join("Other.wav")).is_err());
    assert!(lake_core::library::finish_take(&path).is_err());
    assert!(std::fs::read(&path)? == written);
    assert_eq!(files_under(&lib.root.join("inbox")), vec![path]);
    Ok(())
}

#[test]
fn a_take_cut_short_by_a_crash_keeps_every_whole_piece_recorded_before_it() -> Result<()> {
    use lake_audio::capture::WavWriter;
    let tmp = tempfile::tempdir()?;
    let (lib, _key) = protected_library(&tmp.path().join("Lake"))?;
    let samples = take_samples(288_000);
    let want = plain_take(tmp.path(), &samples);
    let piece = 64 * 1024;

    // the program dies: the writer is never finished
    let crashed = lib.root.join("inbox").join("Crashed.wav");
    let sink = lake_core::library::take_sink(&crashed)?.expect("a locking writer");
    let mut take = WavWriter::into_sink(sink, 48_000)?;
    take.write(&samples)?;
    std::mem::forget(take);
    let frames = lake_core::library::finish_take(&crashed)?.expect("a locked take");
    // at most the last piece is gone
    let kept = 44 + frames as usize * 2;
    assert!(kept + piece >= want.len() && kept < want.len(), "{frames}");
    let saved = lake_core::library::read(&crashed)?;
    assert_eq!(saved.len(), kept);
    assert!(saved[44..] == want[44..kept]);
    assert_eq!(
        lake_core::library::decode(&crashed)?.frames() as u64,
        frames
    );
    assert!(vault::is_sealed(&std::fs::read(&crashed)?));

    // the power goes in the middle of a write: the file ends inside a piece
    let torn = lib.root.join("inbox").join("Torn.wav");
    let sink = lake_core::library::take_sink(&torn)?.expect("a locking writer");
    let mut take = WavWriter::into_sink(sink, 48_000)?;
    take.write(&samples)?;
    std::mem::forget(take);
    let on_disk = std::fs::read(&torn)?;
    std::fs::write(&torn, &on_disk[..on_disk.len() - 1000])?;
    let torn_frames = lake_core::library::finish_take(&torn)?.expect("a locked take");
    assert!(
        torn_frames > 0 && torn_frames < frames,
        "{torn_frames} of {frames}"
    );
    let saved = lake_core::library::read(&torn)?;
    assert!(saved[44..] == want[44..44 + torn_frames as usize * 2]);

    // a take damaged in its middle is not cut there: it is left as it is
    let damaged = lib.root.join("inbox").join("Damaged.wav");
    let sink = lake_core::library::take_sink(&damaged)?.expect("a locking writer");
    let mut take = WavWriter::into_sink(sink, 48_000)?;
    take.write(&samples)?;
    take.finish()?;
    let mut on_disk = std::fs::read(&damaged)?;
    let middle = on_disk.len() / 2;
    on_disk[middle] ^= 1;
    std::fs::write(&damaged, &on_disk)?;
    let refused = lake_core::library::finish_take(&damaged).unwrap_err();
    assert!(
        format!("{refused:#}").contains("left as it is"),
        "{refused:#}"
    );
    assert!(std::fs::read(&damaged)? == on_disk);

    // nothing but the file's start reached the disk: no take, and the file is left
    let empty = lib.root.join("inbox").join("Empty.wav");
    let sink = lake_core::library::take_sink(&empty)?.expect("a locking writer");
    std::mem::forget(WavWriter::into_sink(sink, 48_000)?);
    let before = std::fs::read(&empty)?;
    assert_eq!(lake_core::library::finish_take(&empty)?, Some(0));
    assert!(std::fs::read(&empty)? == before);
    Ok(())
}

#[test]
fn a_plain_library_records_into_the_file_itself() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let path = lib.root.join("inbox").join("Recording.wav");
    assert!(lake_core::library::take_sink(&path)?.is_none());
    assert!(!path.exists());
    let want = plain_take(tmp.path(), &take_samples(4800));
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, &want)?;
    assert_eq!(lake_core::library::finish_take(&path)?, None);
    assert!(std::fs::read(&path)? == want);
    Ok(())
}
