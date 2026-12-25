//! A protected library (docs/VAULT.md) through the same code as a plain one:
//! import, edits, speakers, searches, trash, export and a rebuilt index, with
//! nothing made from the recording left readable in the library's files.
// A Windows build cannot lock an index yet (`index::can_lock`), so it has no
// protected library to test here. What it does have is tested in
// `library.rs` and `index.rs`: the files of one, and that it refuses the rest.
#![cfg(not(windows))]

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
