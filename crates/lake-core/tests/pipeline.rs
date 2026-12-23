//! The whole loop without a speech model: a fake recogniser, a generated WAV,
//! import, routing, note, index, hooks, export, corrections, reindex.
use std::path::Path;

use anyhow::Result;
use lake_core::engines::{
    Engines, EnrichInput, Enricher, Enrichment, Evidence, LabelScore, RouteInput, Routed, Router,
    TimeRange, Transcriber,
};
use lake_core::speakers::{Diarization, Diarizer, Turn, Voice};
use lake_core::transcript::{Segment, Transcript, Word};
use lake_core::{Index, Library};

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
        pcm: &[f32],
        _language: Option<&str>,
        progress: &mut dyn FnMut(f32),
    ) -> Result<Transcript> {
        assert!(!pcm.is_empty());
        progress(1.0);
        let mut t = Transcript::new("fake", "fake-model");
        t.language = Some("en".into());
        t.segments.push(Segment {
            start_ms: 0,
            end_ms: 1500,
            text: "Remember to buy milk tomorrow. We should call Anna about the gasket.".into(),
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

/// Two voices: the first speaks 0 to 0.7 s, the second 0.7 to 1.5 s.
struct FakeDiarizer;
impl Diarizer for FakeDiarizer {
    fn id(&self) -> &str {
        "fake"
    }
    fn model(&self) -> &str {
        "fake-voices"
    }
    fn diarize(&self, pcm: &[f32], progress: &mut dyn FnMut(f32)) -> Result<Diarization> {
        assert_eq!(pcm.len(), 24_000);
        progress(1.0);
        Ok(Diarization {
            turns: vec![
                Turn {
                    start_ms: 0,
                    end_ms: 700,
                    voice: 1,
                },
                Turn {
                    start_ms: 700,
                    end_ms: 1500,
                    voice: 0,
                },
            ],
            voices: vec![
                Voice {
                    print: vec![0.0, 1.0],
                    talk_ms: 800,
                    ..Default::default()
                },
                Voice {
                    print: vec![1.0, 0.0],
                    talk_ms: 700,
                    ..Default::default()
                },
            ],
        })
    }
    fn print(&self, _pcm: &[f32]) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
}

/// Says what it is told; records what it is taught.
struct FixedRouter {
    id: &'static str,
    on: Vec<&'static str>,
    /// The parts it calls media.
    media: Vec<TimeRange>,
    taught: std::sync::Mutex<Vec<(String, String, Option<bool>)>>,
}
impl FixedRouter {
    fn new(on: &[&'static str]) -> Self {
        FixedRouter {
            id: "fixed-router",
            on: on.to_vec(),
            media: Vec::new(),
            taught: Default::default(),
        }
    }
}
impl Router for FixedRouter {
    fn id(&self) -> &str {
        self.id
    }
    fn route(&self, input: &RouteInput) -> Result<Routed> {
        assert!(!input.transcript.text().is_empty());
        let scores = lake_core::labels::LABELS
            .iter()
            .map(|l| {
                // as the real router: a memory when it is nothing else
                let on = if l.id == lake_core::labels::MEMORY {
                    self.on.is_empty()
                } else {
                    self.on.contains(&l.id)
                };
                LabelScore {
                    label: l.id.into(),
                    score: if on { 0.9 } else { 0.1 },
                    on,
                    evidence: on.then(|| Evidence {
                        text: "Remember to buy milk tomorrow.".into(),
                        start_ms: Some(0),
                    }),
                }
            })
            .collect();
        Ok(Routed {
            scores,
            media: self.media.clone(),
        })
    }
    fn teach(&self, key: &str, _input: &RouteInput, label: &str, on: Option<bool>) -> Result<()> {
        self.taught
            .lock()
            .unwrap()
            .push((key.into(), label.into(), on));
        Ok(())
    }
    fn save(&self) -> Result<()> {
        Ok(())
    }
}

struct FixedEnricher;
impl Enricher for FixedEnricher {
    fn id(&self) -> &str {
        "fixed"
    }
    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
        let t = input.transcript;
        Ok(Enrichment {
            title: t.text().split('.').next().unwrap_or("").to_string(),
            summary: Some("A short memo.".into()),
            actions: vec!["call Anna about the gasket".into()],
            tags: vec!["memo".into()],
            people: vec!["Anna".into()],
        })
    }
}

/// 1.5 s of a 440 Hz tone at 16 kHz, mono, 16-bit WAV.
fn write_wav(path: &Path) {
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
    std::fs::write(path, out).unwrap();
}

#[test]
fn import_writes_note_index_export_and_learns() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Lake");
    let lib = Library::open_or_create(&root)?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);

    // export to a vault folder, obsidian template
    let mut cfg = lib.config()?;
    cfg.export.enabled = true;
    cfg.export.path = tmp.path().join("vault").to_string_lossy().into_owned();
    cfg.save(&lib.config_path())?;

    // a hook that adds a tag and a property (unix only)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = lib.hooks_dir().join("on-memory").join("10-tag.sh");
        std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{\"tags\":[\"hooked\"],\"properties\":{\"reviewed\":\"no\"}}'\n")?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    }

    let router = FixedRouter::new(&["reminder", "research"]);
    let mut stages = Vec::new();
    let m = {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(&router),
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
            embedder: None,
        };
        let mut on = |p: lake_core::pipeline::Progress| stages.push(p.stage);
        lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?
    };

    assert_eq!(m.duration_ms, 1500);
    assert_eq!(m.labels, ["reminder", "research"]);
    assert_eq!(m.labels_by(), Some("lake"));
    assert_eq!(m.routing.len(), lake_core::labels::LABELS.len());
    assert_eq!(m.provenance.router.as_deref(), Some("fixed-router"));
    assert!(m.category.is_none());
    assert_eq!(m.title, "Remember to buy milk tomorrow");
    assert_eq!(m.people, vec!["Anna".to_string()]);
    assert!(m.tags.contains(&"memo".to_string()));
    #[cfg(unix)]
    {
        assert!(
            m.tags.contains(&"hooked".to_string()),
            "hook tag missing: {:?}",
            m.tags
        );
        assert_eq!(m.extra.get("reviewed").and_then(|v| v.as_str()), Some("no"));
    }
    for s in lake_core::pipeline::STAGES {
        assert!(m.stage_done(s), "stage {s} not done: {:?}", m.stages);
    }
    assert!(stages.contains(&"transcribe"));
    assert!(stages.contains(&"route"));
    assert!(stages.contains(&"speakers"));
    assert_eq!(m.provenance.diarizer.as_deref(), Some("fake-voices"));

    // files
    let dir = lib.find_dir(&m.id).expect("memory dir");
    for f in [
        "source.wav",
        "peaks.json",
        "transcript.json",
        "memory.json",
        "memory.md",
    ] {
        assert!(dir.join(f).exists(), "{f} missing");
    }
    let note = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(note.starts_with("---\nlake_id: "));
    assert!(note.contains("- [ ] call Anna about the gasket"));
    assert!(note.contains("`00:00:00` Remember to buy milk tomorrow."));
    assert!(note.contains("\nlabels: [reminder, research]\n"), "{note}");

    // export happened, obsidian embed present
    assert_eq!(m.exports.len(), 1, "{:?}", m.exports);
    let exported = std::fs::read_to_string(&m.exports[0].path)?;
    assert!(exported.contains("![["), "obsidian embed missing");
    assert!(Path::new(&cfg.export.path)
        .join("Lake")
        .join("attachments")
        .exists());

    // index and search
    assert_eq!(index.count()?, 1);
    let hits = index.search("milk", 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(index.list(10)?[0].title, m.title);
    assert_eq!(index.list(10)?[0].labels, ["reminder", "research"]);
    let counts = index.label_counts()?;
    assert_eq!(counts.len(), lake_core::labels::LABELS.len());
    assert!(counts.contains(&("research".into(), 1)) && counts.contains(&("memory".into(), 0)));

    // a correction teaches the router and re-exports without clobbering
    let m2 =
        lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "research", Some(false))?;
    assert_eq!(m2.labels, ["reminder"]);
    assert_eq!(m2.labels_by(), Some("user"));
    assert_eq!(
        *router.taught.lock().unwrap(),
        [(m.id.clone(), "research".to_string(), Some(false))]
    );
    // confirming what Lake said is no lesson: the example is dropped, not added
    let m2b =
        lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "reminder", Some(true))?;
    assert_eq!(m2b.labels, ["reminder"]);
    assert_eq!(
        router.taught.lock().unwrap().last().unwrap(),
        &(m.id.clone(), "reminder".to_string(), None)
    );
    let m2 = lake_core::edit::set_label(
        &lib,
        &index,
        Some(&router),
        &m.id,
        "conversation",
        Some(true),
    )?;
    assert_eq!(m2.labels, ["conversation", "reminder"]);
    // "idea" was a label of the first routers
    assert!(lake_core::edit::set_label(&lib, &index, None, &m.id, "idea", Some(true)).is_err());
    assert!(lake_core::edit::set_label(&lib, &index, None, &m.id, "bogus", Some(true)).is_err());
    assert_eq!(index.list(10)?[0].labels, ["conversation", "reminder"]);
    assert_eq!(
        m2.exports.len(),
        1,
        "re-export must replace the record, not add one"
    );
    let exported2 = std::fs::read_to_string(&m2.exports[0].path)?;
    assert!(
        exported2.contains("labels: [conversation, reminder]"),
        "{exported2}"
    );

    // a title change renames the note; the user-edited old note is kept, untouched
    std::fs::write(&m2.exports[0].path, format!("{exported2}\nmy own line\n"))?;
    let old_path = m2.exports[0].path.clone();
    let m3 = lake_core::edit::set_title(&lib, &index, &m.id, "Milk and Anna")?;
    let new_path = m3.exports.last().unwrap().path.clone();
    assert_ne!(new_path, old_path);
    assert!(new_path.contains("Milk and Anna"), "{new_path}");
    assert!(std::fs::read_to_string(&old_path)?.contains("my own line"));
    assert_eq!(m3.exports.len(), 2, "{:?}", m3.exports);

    // another rename: the previous note is still Lake's own, so it is replaced
    let m4 = lake_core::edit::set_title(&lib, &index, &m.id, "Milk, Anna, gasket")?;
    assert!(
        !Path::new(&new_path).exists(),
        "superseded note should be gone"
    );
    assert_eq!(m4.exports.len(), 2, "{:?}", m4.exports);

    // reindex reproduces the index
    let before = index.list(10)?;
    let n = index.rebuild(&lib)?;
    assert_eq!(n, 1);
    let after = index.list(10)?;
    assert_eq!(
        serde_json::to_string(&before)?,
        serde_json::to_string(&after)?
    );

    // resume is a no-op on a finished memory
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on2 = |_p: lake_core::pipeline::Progress| {};
    let m5 = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on2)?;
    assert_eq!(m5.title, "Milk, Anna, gasket");
    assert_eq!(m5.labels, ["conversation", "reminder"]);
    Ok(())
}

fn import(
    lib: &Library,
    index: &Index,
    router: Option<&dyn Router>,
    wav: &Path,
) -> Result<lake_core::Memory> {
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router,
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    lake_core::pipeline::import_file(lib, index, &mut engines, wav, &mut on)
}

/// Without the router's model a memory is still transcribed and written; it
/// gets its labels, note and index entry once the model is there.
#[test]
fn routing_waits_for_its_model_and_catches_up() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);

    let m = import(&lib, &index, None, &wav)?;
    assert_eq!(
        m.status(),
        "done",
        "a memory without labels is still complete"
    );
    assert_eq!(m.stages["route"].state, "pending");
    assert!(m.labels.is_empty());
    assert_eq!(m.people, ["Anna"]);
    let dir = lib.find_dir(&m.id).unwrap();

    let router = FixedRouter::new(&["conversation", "reminder"]);
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert!(m.stage_done("route"));
    assert_eq!(m.labels, ["conversation", "reminder"]);
    let note = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(note.contains("labels: [conversation, reminder]"), "{note}");
    assert_eq!(index.list(5)?[0].labels, ["conversation", "reminder"]);
    Ok(())
}

/// A clip that is none of the specific labels is a memory; what the user says
/// about it wins, survives a later re-route, and can be handed back.
#[test]
fn every_clip_has_a_label_and_overrides_stick() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("note.wav");
    write_wav(&wav);

    let router = FixedRouter::new(&[]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    assert_eq!(m.labels, ["memory"]);
    assert_eq!(index.list(5)?[0].labels, ["memory"]);
    assert!(index.label_counts()?.contains(&("memory".into(), 1)));

    // the user says it was a conversation: that, and no longer "memory"
    let m = lake_core::edit::set_label(
        &lib,
        &index,
        Some(&router),
        &m.id,
        "conversation",
        Some(true),
    )?;
    assert_eq!(m.labels, ["conversation"]);

    // routing again (say, after a better model) keeps what the user said
    let dir = lib.find_dir(&m.id).unwrap();
    let mut mm = Library::read_memory(&dir)?;
    mm.mark("route", "pending", None);
    Library::write_memory(&dir, &mm)?;
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.labels, ["conversation"]);
    // handing the label back to Lake makes it a memory again
    let m = lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "conversation", None)?;
    assert_eq!(m.labels, ["memory"]);

    // Lake says conversation and the user turns it off: a memory, not nothing
    let talk = FixedRouter::new(&["conversation"]);
    let wav2 = tmp.path().join("talk.wav");
    write_wav_hz(&wav2, 660.0); // other audio: the same bytes would be the same memory
    let t = import(&lib, &index, Some(&talk), &wav2)?;
    assert_eq!(t.labels, ["conversation"]);
    let t = lake_core::edit::set_label(
        &lib,
        &index,
        Some(&talk),
        &t.id,
        "conversation",
        Some(false),
    )?;
    assert_eq!(t.labels, ["memory"]);
    Ok(())
}

/// Libraries from before labels: memory.json with a category, an index
/// without the labels column. Both open; routing fills the labels in.
#[test]
fn older_libraries_open_and_route() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    // an index made by the previous version
    {
        let conn = rusqlite::Connection::open(lib.index_path())?;
        conn.execute_batch(
            "CREATE TABLE memories (id TEXT PRIMARY KEY, dir TEXT NOT NULL, created_at TEXT NOT NULL, started_at TEXT,
             whenat TEXT NOT NULL, duration_ms INTEGER NOT NULL DEFAULT 0, title TEXT NOT NULL DEFAULT '', category TEXT,
             tags TEXT NOT NULL DEFAULT '[]', people TEXT NOT NULL DEFAULT '[]', summary TEXT, language TEXT,
             source_kind TEXT NOT NULL DEFAULT 'file', source_name TEXT, status TEXT NOT NULL DEFAULT 'done');",
        )?;
    }
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let router = FixedRouter::new(&["reminder"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    let dir = lib.find_dir(&m.id).unwrap();
    // make it look like an old memory: a category, no route stage, no labels
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("memory.json"))?)?;
    let o = json.as_object_mut().unwrap();
    o.remove("labels");
    o.remove("routing");
    o.remove("label_overrides");
    o.remove("hook_labels");
    o.insert("category".into(), "Note to self".into());
    o.insert("category_source".into(), "lake".into());
    o["stages"].as_object_mut().unwrap().remove("route");
    std::fs::write(
        dir.join("memory.json"),
        serde_json::to_string_pretty(&json)?,
    )?;
    let old = Library::read_memory(&dir)?;
    assert_eq!(old.category.as_deref(), Some("Note to self"));
    assert!(old.labels.is_empty() && !old.stages.contains_key("route"));

    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.labels, ["reminder"]);
    assert_eq!(index.list(5)?[0].labels, ["reminder"]);
    Ok(())
}

/// Speaker labels end up in the transcript, speakers.json and the note, and
/// naming a voice teaches the library: the next recording with that voice
/// carries the name.
#[test]
fn speakers_are_labelled_named_and_remembered() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    // two different recordings: the same audio twice would be one memory
    let import = |name: &str, hz: f32| -> Result<std::path::PathBuf> {
        let wav = tmp.path().join(name);
        write_wav_hz(&wav, hz);
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
            embedder: None,
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
        Ok(lib.find_dir(&m.id).unwrap())
    };
    let first = import("one.wav", 440.0)?;
    let sp = lake_core::speakers::Speakers::read(&first)?.expect("speakers.json");
    assert_eq!(sp.speakers.len(), 2);
    assert_eq!(sp.speakers[0].label, "Speaker 1");
    let t = Library::read_transcript(&first)?.unwrap();
    assert_eq!(t.segments[0].speaker.as_deref(), Some("Speaker 1"));
    assert_eq!(t.segments[0].speaker_id.as_deref(), Some("S1"));
    let note = std::fs::read_to_string(first.join("memory.md"))?;
    assert!(note.contains("**Speaker 1**"), "{note}");

    // name the first voice; the second recording recognises it
    let changed = lake_core::edit::name_speaker(&lib, &index, &first, "S1", "Anna")?;
    assert_eq!(changed, 0);
    let t = Library::read_transcript(&first)?.unwrap();
    assert_eq!(t.segments[0].speaker.as_deref(), Some("Anna"));
    assert!(std::fs::read_to_string(first.join("memory.md"))?.contains("**Anna**"));
    let second = import("two.wav", 660.0)?;
    let sp2 = lake_core::speakers::Speakers::read(&second)?.unwrap();
    assert_eq!(sp2.speakers[0].label, "Anna");
    assert_eq!(sp2.speakers[0].source, "voice");
    assert_eq!(sp2.speakers[1].label, "Speaker 1");

    // "me" on the other voice of the second memory relabels the first one too
    let changed = lake_core::edit::name_speaker(&lib, &index, &second, "S2", "me")?;
    assert_eq!(changed, 1);
    let sp1 = lake_core::speakers::Speakers::read(&first)?.unwrap();
    assert_eq!(sp1.speakers[1].label, "Me");
    assert_eq!(sp1.speakers[0].label, "Anna");

    // renaming the person reaches every memory with that voice
    let book = lake_core::speakers::VoiceBook::load(&lib.root)?;
    let anna = book
        .voices
        .iter()
        .find(|v| v.name == "Anna")
        .unwrap()
        .id
        .clone();
    let changed = lake_core::edit::rename_voice(&lib, &index, &anna, "Anna Kovacs")?;
    assert_eq!(changed, 2);
    let sp2 = lake_core::speakers::Speakers::read(&second)?.unwrap();
    assert_eq!(sp2.speakers[0].label, "Anna Kovacs");
    assert!(std::fs::read_to_string(second.join("memory.md"))?.contains("**Anna Kovacs**"));

    // naming a speaker someone new makes a new person, the old one stays
    lake_core::edit::name_speaker(&lib, &index, &second, "S1", "Bea")?;
    let book = lake_core::speakers::VoiceBook::load(&lib.root)?;
    assert_eq!(
        book.voices.len(),
        3,
        "{:?}",
        book.voices.iter().map(|v| &v.name).collect::<Vec<_>>()
    );
    assert_eq!(
        lake_core::speakers::Speakers::read(&first)?
            .unwrap()
            .speakers[0]
            .label,
        "Anna Kovacs"
    );

    // forgetting a voice: names typed into a memory stay, recognitions go
    // (and fall to the next voice that matches)
    lake_core::edit::forget_voice(&lib, &index, &anna)?;
    assert_eq!(
        lake_core::speakers::Speakers::read(&first)?
            .unwrap()
            .speakers[0]
            .label,
        "Anna Kovacs"
    );
    Ok(())
}

/// Transcribing a memory again keeps the title the user typed.
#[test]
fn a_typed_title_survives_transcribing_again() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("clip.wav");
    write_wav(&wav);
    let m = import(&lib, &index, None, &wav)?;
    let lakes_title = m.title.clone();
    let dir = lib.find_dir(&m.id).unwrap();
    let again = |dir: &Path| -> Result<lake_core::Memory> {
        let mut m = Library::read_memory(dir)?;
        for stage in ["transcribe", "route", "enrich", "write"] {
            m.stages.remove(stage);
        }
        Library::write_memory(dir, &m)?;
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: None,
            embedder: None,
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)
    };
    // Lake's own title is Lake's to improve
    assert_eq!(again(&dir)?.title, lakes_title);
    lake_core::edit::set_title(&lib, &index, &m.id, "Call with the board maker")?;
    assert!(index.has_correction(&m.id, "title")?);
    let m = again(&dir)?;
    assert_eq!(m.title, "Call with the board maker");
    assert!(std::fs::read_to_string(dir.join("memory.md"))?.contains("Call with the board maker"));
    Ok(())
}

/// What a memory teaches Lake about a voice is counted once however often
/// its speaker stage runs, and is taken back when the user changes the name.
#[test]
fn a_voice_is_taught_once_and_corrections_take_it_back() -> Result<()> {
    use lake_core::edit::name_speaker;
    use lake_core::speakers::{Speakers, VoiceBook, ME};
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let clips = std::cell::Cell::new(0.0f32);
    let run = |dir: Option<&Path>| -> Result<std::path::PathBuf> {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
            embedder: None,
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        match dir {
            // `lake speakers <id>`: the speaker stage alone, again
            Some(dir) => {
                let mut m = Library::read_memory(dir)?;
                m.stages.remove("speakers");
                Library::write_memory(dir, &m)?;
                lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)?;
                Ok(dir.to_path_buf())
            }
            None => {
                // another recording each time: the same audio again would
                // be the memory Lake already has
                let wav = tmp.path().join("clip.wav");
                clips.set(clips.get() + 1.0);
                write_wav_hz(&wav, 400.0 + 40.0 * clips.get());
                let m =
                    lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
                Ok(lib.find_dir(&m.id).unwrap())
            }
        }
    };
    let book = || VoiceBook::load(&lib.root);
    let names = |b: &VoiceBook| -> Vec<(String, u32)> {
        b.voices
            .iter()
            .map(|v| (v.name.clone(), v.samples))
            .collect()
    };
    let label = |dir: &Path, i: usize| -> Result<(String, String)> {
        let s = Speakers::read(dir)?.unwrap().speakers.swap_remove(i);
        Ok((s.label, s.source))
    };

    let one = run(None)?;
    name_speaker(&lib, &index, &one, "S1", "Anna")?;
    let print = book()?.voices[0].print.clone();
    // the same name again, and the speaker stage again, three times
    name_speaker(&lib, &index, &one, "S1", "Anna")?;
    for _ in 0..3 {
        run(Some(&one))?;
    }
    let b = book()?;
    assert_eq!(names(&b), [("Anna".to_string(), 1)]);
    assert_eq!(b.voices[0].print, print);
    assert_eq!(label(&one, 0)?, ("Anna".into(), "user".into()));

    // it was Bea, not Anna: Anna is not left behind with Bea's voice
    let two = run(None)?;
    assert_eq!(label(&two, 0)?, ("Anna".into(), "voice".into()));
    name_speaker(&lib, &index, &one, "S1", "Bea")?;
    assert_eq!(names(&book()?), [("Bea".to_string(), 1)]);
    // and the memory that had recognised "Anna" follows
    assert_eq!(label(&two, 0)?, ("Bea".into(), "voice".into()));

    // no name at all: Lake forgets the voice, the other memory goes back
    name_speaker(&lib, &index, &one, "S1", "")?;
    assert!(book()?.voices.is_empty());
    assert_eq!(label(&one, 0)?, ("Speaker 1".into(), String::new()));
    assert_eq!(label(&two, 0)?, ("Speaker 1".into(), String::new()));

    // Me moves from one speaker to the other: one Me, taught once
    name_speaker(&lib, &index, &one, "S1", "me")?;
    name_speaker(&lib, &index, &one, "S2", "me")?;
    let b = book()?;
    assert_eq!(names(&b), [("Me".to_string(), 1)]);
    assert_eq!(b.get(ME).unwrap().taught[0].print, [0.0, 1.0]);
    assert_eq!(label(&one, 0)?.0, "Speaker 1");
    assert_eq!(label(&two, 1)?, ("Me".into(), "voice".into()));

    // a forgotten voice does not come back when the speaker stage runs again
    lake_core::edit::forget_voice(&lib, &index, ME)?;
    assert_eq!(label(&two, 1)?, ("Speaker 2".into(), String::new()));
    run(Some(&one))?;
    assert!(book()?.voices.is_empty());
    // the name typed into that memory stays there
    assert_eq!(label(&one, 1)?, ("Me".into(), "user".into()));
    Ok(())
}

/// Forgetting a person takes their voice print out of every file of the
/// library, deleted memories included. A name typed into a memory stays.
#[test]
fn forgetting_a_person_removes_their_voice_print_everywhere() -> Result<()> {
    use lake_core::edit::{forget_voice, name_speaker};
    use lake_core::speakers::{Speaker, Speakers, VoiceBook};
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let clips = std::cell::Cell::new(0.0f32);
    let run = |dir: Option<&Path>| -> Result<std::path::PathBuf> {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
            embedder: None,
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        match dir {
            // the speaker stage alone, again
            Some(dir) => {
                let mut m = Library::read_memory(dir)?;
                m.stages.remove("speakers");
                Library::write_memory(dir, &m)?;
                lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)?;
                Ok(dir.to_path_buf())
            }
            None => {
                let wav = tmp.path().join("clip.wav");
                clips.set(clips.get() + 1.0);
                write_wav_hz(&wav, 400.0 + 40.0 * clips.get());
                let m =
                    lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
                Ok(lib.find_dir(&m.id).unwrap())
            }
        }
    };
    let speaker = |dir: &Path, i: usize| -> Result<Speaker> {
        Ok(Speakers::read(dir)?.unwrap().speakers.swap_remove(i))
    };
    let anna_id = || -> Result<Option<String>> {
        Ok(VoiceBook::load(&lib.root)?
            .voices
            .iter()
            .find(|v| v.name == "Anna")
            .map(|v| v.id.clone()))
    };

    // Anna is named in one memory and recognised in two more, one of which
    // is then deleted
    let named = run(None)?;
    name_speaker(&lib, &index, &named, "S1", "Anna")?;
    let heard = run(None)?;
    let binned = run(None)?;
    assert_eq!(speaker(&heard, 0)?.source, "voice");
    let binned_id = Library::id_from_dir(&binned)?;
    lake_core::edit::delete(&lib, &index, &binned_id)?;
    let binned = lib.root.join("trash").join(binned.file_name().unwrap());
    assert_eq!(speaker(&binned, 0)?.label, "Anna");
    for dir in [&named, &heard, &binned] {
        assert!(!speaker(dir, 0)?.print.is_empty());
    }

    forget_voice(&lib, &index, &anna_id()?.unwrap())?;
    assert!(anna_id()?.is_none());
    // her print is in no memory; the other speaker of each keeps theirs
    for dir in [&named, &heard, &binned] {
        assert!(speaker(dir, 0)?.print.is_empty(), "{}", dir.display());
        assert!(!speaker(dir, 1)?.print.is_empty(), "{}", dir.display());
    }
    // the name typed into a memory stays; where she was only recognised it goes
    let s = speaker(&named, 0)?;
    assert_eq!((s.label.as_str(), s.source.as_str()), ("Anna", "user"));
    let s = speaker(&heard, 0)?;
    assert_eq!((s.label.as_str(), s.voice_id), ("Speaker 1", None));
    let t = Library::read_transcript(&named)?.unwrap();
    assert_eq!(t.segments[0].speaker.as_deref(), Some("Anna"));

    // the speaker stage running again keeps the typed name, and does not
    // bring back the print of a voice Lake was told to forget
    run(Some(&named))?;
    let s = speaker(&named, 0)?;
    assert_eq!((s.label.as_str(), s.source.as_str()), ("Anna", "user"));
    assert!(s.print.is_empty());
    assert!(anna_id()?.is_none());

    // naming her again makes her a person Lake knows by name only, until
    // the speaker stage has heard the recording again
    name_speaker(&lib, &index, &named, "S1", "Anna")?;
    let anna = anna_id()?.expect("known again");
    let known = |id: &str| -> Result<Vec<f32>> {
        Ok(VoiceBook::load(&lib.root)?.get(id).unwrap().print.clone())
    };
    assert!(known(&anna)?.is_empty());
    assert_eq!(speaker(&heard, 0)?.label, "Speaker 1");
    run(Some(&named))?;
    assert_eq!(anna_id()?, Some(anna.clone()));
    assert!(!speaker(&named, 0)?.print.is_empty());
    assert!(!known(&anna)?.is_empty());
    Ok(())
}

/// No speaker models: the memory is done without labels, and the speakers
/// stage runs by itself once a diarizer is there.
#[test]
fn speakers_wait_for_their_models() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let mut on = |_: lake_core::pipeline::Progress| {};
    let m = {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: None,
            embedder: None,
        };
        lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?
    };
    assert_eq!(m.status(), "done");
    assert!(!m.stage_done("speakers"));
    let dir = lib.find_dir(&m.id).unwrap();
    assert!(lake_core::speakers::Speakers::read(&dir)?.is_none());
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: None,
        enricher: &FixedEnricher,
        diarizer: Some(&FakeDiarizer),
        embedder: None,
    };
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert!(m.stage_done("speakers"));
    assert!(std::fs::read_to_string(dir.join("memory.md"))?.contains("**Speaker 1**"));
    Ok(())
}

/// No speech model yet: the file is in the library (and the timeline) as
/// waiting to transcribe, and `process` finishes it once a model is there.
#[test]
fn ingest_lists_the_memory_before_any_model() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("Droplet 2026-12-20 12.00.00.wav");
    write_wav(&wav);

    let mut on = |_: lake_core::pipeline::Progress| {};
    let dir = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?.dir;
    let listed = index.list(10)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, "transcribing");
    assert_eq!(listed[0].duration_ms, 1500);
    assert_eq!(
        listed[0].source_name.as_deref(),
        Some("Droplet 2026-12-20 12.00.00.wav")
    );

    let router = FixedRouter::new(&["reminder"]);
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.status(), "done");
    assert_eq!(m.labels, ["reminder"]);
    assert_eq!(index.list(10)?[0].status, "done");
    Ok(())
}

/// Titles the clip by how much of it is its wearer's own.
struct PartsEnricher;
impl Enricher for PartsEnricher {
    fn id(&self) -> &str {
        "parts"
    }
    fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
        Ok(Enrichment {
            title: format!("{} media parts", input.media.len()),
            summary: None,
            actions: if input.media.is_empty() {
                vec!["call Anna".into()]
            } else {
                Vec::new()
            },
            tags: Vec::new(),
            people: Vec::new(),
        })
    }
}

/// A memory sorted by an older router is sorted again by the new one, and its
/// title and action items are worked out again from the parts that are not
/// media. A title typed by hand stays. A Droplet clip's time comes from its name.
#[test]
fn a_new_router_sorts_again_and_retitles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("Droplet 2026-12-20 12.00.00.wav");
    write_wav(&wav);
    let named = tmp.path().join("Droplet 2026-12-20 12.05.00.wav");
    write_wav_hz(&named, 523.0);

    let old = FixedRouter::new(&["conversation"]);
    let run = |router: &FixedRouter, dir: &Path| {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(router),
            enricher: &PartsEnricher,
            diarizer: None,
            embedder: None,
        };
        let mut on = |_p: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let dir = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?.dir;
    let m = run(&old, &dir)?;
    assert_eq!(m.title, "0 media parts");
    assert_eq!(m.labels, ["conversation"]);
    assert_eq!(m.actions, ["call Anna"]);
    let started = m.started_at.clone().expect("the clip's own time");
    let local = started
        .parse::<jiff::Timestamp>()?
        .to_zoned(jiff::tz::TimeZone::system());
    assert_eq!(
        (local.hour(), local.minute(), local.day()),
        (12, 0, 20),
        "{started}"
    );

    let dir2 = lake_core::pipeline::ingest(&lib, &index, &named, &mut on)?.dir;
    let m2 = run(&old, &dir2)?;
    lake_core::edit::set_title(&lib, &index, &m2.id, "Film night")?;

    // the same router again: nothing to do
    let again = run(&old, &dir)?;
    assert_eq!(serde_json::to_string(&again)?, serde_json::to_string(&m)?);

    let mut new = FixedRouter::new(&[]);
    new.id = "fixed-router-2";
    new.media = vec![TimeRange {
        start_ms: 0,
        end_ms: 1500,
    }];
    let m = run(&new, &dir)?;
    assert_eq!(m.provenance.router.as_deref(), Some("fixed-router-2"));
    assert_eq!(m.labels, ["memory"]);
    assert_eq!(m.media_parts, new.media);
    assert_eq!(m.title, "1 media parts");
    assert!(m.actions.is_empty(), "{:?}", m.actions);
    // (speakers wait for their models, which this test does not have)
    for s in lake_core::pipeline::STAGES
        .iter()
        .filter(|s| **s != "speakers")
    {
        assert!(m.stage_done(s), "stage {s} not done: {:?}", m.stages);
    }
    let note = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(
        note.contains("1 media parts") && note.contains("labels: [memory]"),
        "{note}"
    );
    assert_eq!(index.search("media parts", 10)?.len(), 1);

    let m2 = run(&new, &dir2)?;
    assert_eq!(m2.labels, ["memory"]);
    assert_eq!(m2.title, "Film night", "a title typed by hand stays");
    Ok(())
}

/// A WAV like `write_wav`'s with another pitch, so its bytes differ.
fn write_wav_hz(path: &Path, hz: f32) {
    write_wav(path);
    let mut bytes = std::fs::read(path).unwrap();
    let rate = 16_000f32;
    for (i, s) in bytes[44..].chunks_exact_mut(2).enumerate() {
        let v = (2.0 * std::f32::consts::PI * hz * i as f32 / rate).sin() * 0.3;
        s.copy_from_slice(&((v * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// Importing is idempotent: the same audio twice (under any name) is one
/// memory; other audio is another; a deleted memory can come back.
#[test]
fn importing_the_same_audio_again_gives_the_same_memory() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let a = tmp.path().join("standup.wav");
    let a_copy = tmp.path().join("standup (1).wav");
    let b = tmp.path().join("other.wav");
    write_wav(&a);
    std::fs::copy(&a, &a_copy)?;
    write_wav_hz(&b, 660.0);
    let mut on = |_: lake_core::pipeline::Progress| {};

    let first = lake_core::pipeline::ingest(&lib, &index, &a, &mut on)?;
    assert!(!first.duplicate);
    let again = lake_core::pipeline::ingest(&lib, &index, &a, &mut on)?;
    assert!(again.duplicate, "the same file is recognised");
    assert_eq!(again.dir, first.dir);
    let renamed = lake_core::pipeline::ingest(&lib, &index, &a_copy, &mut on)?;
    assert!(renamed.duplicate, "the bytes count, not the name");
    assert_eq!(renamed.dir, first.dir);
    assert_eq!(index.count()?, 1);
    assert_eq!(lib.memory_dirs().len(), 1, "no second folder on disk");

    let other = lake_core::pipeline::ingest(&lib, &index, &b, &mut on)?;
    assert!(!other.duplicate, "different audio is a different memory");
    assert_eq!(index.count()?, 2);

    // the whole import, twice: still one memory, processed once
    let router = FixedRouter::new(&["reminder"]);
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let m1 = lake_core::pipeline::import_file(&lib, &index, &mut engines, &a, &mut on)?;
    let m2 = lake_core::pipeline::import_file(&lib, &index, &mut engines, &a, &mut on)?;
    assert_eq!(m1.id, m2.id);
    assert_eq!(index.count()?, 2);

    // deleted on purpose: importing it again brings it back as a new memory
    lake_core::edit::delete(&lib, &index, &m1.id)?;
    let back = lake_core::pipeline::ingest(&lib, &index, &a, &mut on)?;
    assert!(!back.duplicate);
    assert_ne!(back.dir, first.dir);
    assert_eq!(index.count()?, 2);

    // the index is a cache: rebuilt from the files, it still knows the audio
    index.rebuild(&lib)?;
    assert!(lake_core::pipeline::ingest(&lib, &index, &a, &mut on)?.duplicate);
    Ok(())
}

/// Memories made before Lake kept a hash of the source are recognised too,
/// once `backfill_source_hashes` has read them.
#[test]
fn older_memories_are_recognised_after_the_backfill() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("old.wav");
    write_wav(&wav);
    let mut on = |_: lake_core::pipeline::Progress| {};
    let first = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?;

    // make it look like a memory from an older Lake: no hash on disk or in the index
    let mut m = Library::read_memory(&first.dir)?;
    assert!(m.source.sha256.is_some());
    m.source.sha256 = None;
    Library::write_memory(&first.dir, &m)?;
    index.rebuild(&lib)?;
    assert!(
        !std::fs::read_to_string(first.dir.join("memory.json"))?.contains("sha256"),
        "an absent hash is not written as null"
    );

    assert_eq!(lake_core::pipeline::backfill_source_hashes(&index)?, 1);
    assert_eq!(
        lake_core::pipeline::backfill_source_hashes(&index)?,
        0,
        "nothing left to do the second time"
    );
    assert!(Library::read_memory(&first.dir)?.source.sha256.is_some());
    let again = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?;
    assert!(again.duplicate);
    assert_eq!(index.count()?, 1);
    Ok(())
}

/// A file that cannot be read leaves nothing behind in the library.
#[test]
fn a_failed_import_leaves_no_folder_behind() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let mut on = |_: lake_core::pipeline::Progress| {};
    let missing = tmp.path().join("gone.wav");
    assert!(lake_core::pipeline::ingest(&lib, &index, &missing, &mut on).is_err());
    assert_eq!(index.count()?, 0);
    let leftovers = walkdir::WalkDir::new(lib.root.join("memories"))
        .min_depth(1)
        .into_iter()
        .count();
    assert_eq!(leftovers, 0, "no empty memory folder");
    Ok(())
}

/// Edits asked for twice (a double click, a second Save) happen once.
#[test]
fn repeated_edits_change_nothing_the_second_time() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("a.wav");
    write_wav(&wav);
    let router = FixedRouter::new(&["reminder"]);
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
    let corrections = |index: &Index| index.corrections_for(&m.id).map(|c| c.len());

    lake_core::edit::set_title(&lib, &index, &m.id, "  Standup ")?;
    assert_eq!(corrections(&index)?, 1);
    let same = lake_core::edit::set_title(&lib, &index, &m.id, "Standup")?;
    assert_eq!(same.title, "Standup");
    assert_eq!(
        corrections(&index)?,
        1,
        "the same title again is not a correction"
    );

    lake_core::edit::set_label(&lib, &index, None, &m.id, "research", Some(true))?;
    lake_core::edit::set_label(&lib, &index, None, &m.id, "research", Some(true))?;
    assert_eq!(
        corrections(&index)?,
        2,
        "the same label click again is not a correction"
    );
    let back = lake_core::edit::set_label(&lib, &index, None, &m.id, "research", None)?;
    assert!(!back.labels.contains(&"research".to_string()));
    lake_core::edit::set_label(&lib, &index, None, &m.id, "research", None)?;
    assert_eq!(corrections(&index)?, 3);

    lake_core::edit::delete(&lib, &index, &m.id)?;
    lake_core::edit::delete(&lib, &index, &m.id)?;
    assert_eq!(index.count()?, 0);
    assert_eq!(
        std::fs::read_dir(lib.root.join("trash"))?.count(),
        1,
        "deleted once, kept once in the trash"
    );
    Ok(())
}

/// Deleting a memory leaves one copy of its recording, in the trash: the
/// files a Droplet sync left under `droplet/` and the player's copy go, and
/// other clips' files stay.
#[test]
fn deleting_a_memory_removes_the_other_copies_of_its_recording() -> Result<()> {
    use lake_core::clip_note::ClipNote;
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let playback = tmp.path().join("cache").join("playback");
    let clips = lib.root.join("droplet").join("AB12");
    std::fs::create_dir_all(clips.join("raw"))?;
    std::fs::create_dir_all(&playback)?;
    std::fs::write(
        clips.join("synced.txt"),
        "v2 100 1 4 7 1000\nv2 200 2 4 7 2000\n",
    )?;
    let mut on = |_: lake_core::pipeline::Progress| {};
    // two clips as a sync leaves them: FLAC, note, the device's bytes
    let mut synced = |n: u32, hz: f32| -> Result<(std::path::PathBuf, String)> {
        let flac = clips.join(format!("Droplet clip {n}.flac"));
        write_wav_hz(&flac, hz);
        std::fs::write(clips.join("raw").join(format!("{n}.drp")), b"raw!")?;
        let note = ClipNote {
            serial: Some("AB12".into()),
            clip_id: n,
            start_unix: 1_797_767_000 + n,
            start_estimated: false,
            duration_ms: 1_500,
            press_ms: None,
            boot_id: Some(7),
            boot_ms: Some(1_000 * n as u64),
            raw: format!("raw/{n}.drp"),
            raw_sha256: "00".into(),
        };
        std::fs::write(ClipNote::path_for(&flac), serde_json::to_vec(&note)?)?;
        let made = lake_core::pipeline::ingest(&lib, &index, &flac, &mut on)?;
        let id = Library::id_from_dir(&made.dir)?;
        std::fs::write(playback.join(format!("{id}.wav")), b"RIFF")?;
        Ok((flac, id))
    };
    let (gone, gone_id) = synced(1, 440.0)?;
    let (stays, stays_id) = synced(2, 660.0)?;
    let dir = lib.find_dir(&gone_id).unwrap();

    lake_core::edit::delete_from(&lib, &index, &gone_id, Some(&playback))?;
    // one copy is left, in the trash, with the day it was deleted
    let kept = lib.root.join("trash").join(dir.file_name().unwrap());
    assert!(kept.join("source.flac").is_file());
    let listed = lake_core::trash::list(&lib)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, gone_id);
    assert!(listed[0].goes_at > listed[0].deleted_at);
    // the sync's copies and the player's are gone
    assert!(!gone.exists());
    assert!(!ClipNote::path_for(&gone).exists());
    assert!(!clips.join("raw").join("1.drp").exists());
    assert!(!playback.join(format!("{gone_id}.wav")).exists());
    // the other clip is whole, and the Droplet's list of synced clips too
    assert!(stays.is_file() && ClipNote::path_for(&stays).is_file());
    assert!(clips.join("raw").join("2.drp").is_file());
    assert!(playback.join(format!("{stays_id}.wav")).is_file());
    assert_eq!(
        std::fs::read_to_string(clips.join("synced.txt"))?,
        "v2 100 1 4 7 1000\nv2 200 2 4 7 2000\n"
    );

    // a note that points out of its folder removes nothing there
    let outside = tmp.path().join("keep.txt");
    std::fs::write(&outside, "x")?;
    let mut note = ClipNote::read(&stays).unwrap();
    note.raw = "../../../../keep.txt".into();
    std::fs::write(ClipNote::path_for(&stays), serde_json::to_vec(&note)?)?;
    lake_core::edit::delete_from(&lib, &index, &stays_id, Some(&playback))?;
    assert!(outside.is_file());
    assert!(!stays.exists());
    Ok(())
}

/// A clip from a Droplet carries where its button was pressed from the
/// sync's note into the memory and its note; a memory an older Lake imported
/// gets it the next time it is worked on.
#[test]
fn a_droplet_clip_keeps_where_the_button_was_pressed() -> Result<()> {
    use lake_core::clip_note::ClipNote;
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let clips = lib.root.join("droplet").join("AB12");
    std::fs::create_dir_all(&clips)?;
    let flac = clips.join("Droplet 2026-12-20 11.44.34.wav");
    write_wav(&flac);
    let note = ClipNote {
        serial: Some("AB12".into()),
        clip_id: 3,
        start_unix: 1_797_767_074,
        start_estimated: false,
        duration_ms: 1_500,
        press_ms: Some(1_000),
        boot_id: Some(7),
        boot_ms: Some(3_000),
        raw: "raw/3.drp".into(),
        raw_sha256: "00".into(),
    };
    std::fs::write(ClipNote::path_for(&flac), serde_json::to_vec(&note)?)?;
    let router = FixedRouter::new(&[]);
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &flac, &mut on)?;
    assert_eq!(m.source.press_ms, Some(1_000));
    assert_eq!(m.pressed_at(), Some(1_000));
    let dir = lib.find_dir(&m.id).unwrap();
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("memory.json"))?)?;
    assert_eq!(on_disk["source"]["press_ms"], 1_000);
    let md = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(md.contains("\nbutton_pressed: 0:01\n"), "{md}");
    assert!(md.ends_with("`00:00:01` _Button pressed_\n\n"), "{md}");

    // as an older Lake left it: no press in the record or the note
    let mut old = Library::read_memory(&dir)?;
    old.source.press_ms = None;
    Library::write_memory(&dir, &old)?;
    std::fs::write(dir.join("memory.md"), "old note\n")?;
    let again = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(again.source.press_ms, Some(1_000));
    assert_eq!(again.title, m.title);
    let md = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(md.contains("\nbutton_pressed: 0:01\n"), "{md}");

    // a file somebody imported has no press
    let wav = tmp.path().join("memo.wav");
    write_wav_hz(&wav, 660.0);
    let file = lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
    assert_eq!(file.source.press_ms, None);
    let file_dir = lib.find_dir(&file.id).unwrap();
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file_dir.join("memory.json"))?)?;
    assert!(on_disk["source"].get("press_ms").is_none());
    Ok(())
}

/// The enricher is told where the button was pressed, so a title can be about
/// what was said around the press; for a file it is told there was none.
#[test]
fn the_enricher_is_told_where_the_button_was_pressed() -> Result<()> {
    use lake_core::clip_note::ClipNote;
    struct TitlesByPress;
    impl Enricher for TitlesByPress {
        fn id(&self) -> &str {
            "by-press"
        }
        fn enrich(&self, input: &EnrichInput) -> Result<Enrichment> {
            Ok(Enrichment {
                title: match input.press_ms {
                    Some(ms) => format!("Pressed at {ms}"),
                    None => "No press".into(),
                },
                ..Default::default()
            })
        }
    }
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let clip = tmp.path().join("Droplet 2026-12-20 11.44.34.wav");
    write_wav(&clip);
    let mut note = ClipNote {
        serial: Some("AB12".into()),
        clip_id: 3,
        start_unix: 1_797_767_074,
        start_estimated: false,
        duration_ms: 1_500,
        press_ms: Some(1_200),
        boot_id: None,
        boot_ms: None,
        raw: "raw/3.drp".into(),
        raw_sha256: "00".into(),
    };
    std::fs::write(ClipNote::path_for(&clip), serde_json::to_vec(&note)?)?;
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: None,
        enricher: &TitlesByPress,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &clip, &mut on)?;
    assert_eq!(m.title, "Pressed at 1200");

    // a stamp past the end of the recording is not passed on
    let late = tmp.path().join("Droplet 2026-12-20 11.50.00.wav");
    write_wav_hz(&late, 550.0);
    note.press_ms = Some(9_000);
    std::fs::write(ClipNote::path_for(&late), serde_json::to_vec(&note)?)?;
    let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &late, &mut on)?;
    assert_eq!(m.title, "No press");

    let file = tmp.path().join("memo.wav");
    write_wav_hz(&file, 660.0);
    let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &file, &mut on)?;
    assert_eq!(m.title, "No press");
    Ok(())
}

/// A diarizer that hears the voices it is given: (print, start ms, end ms).
struct Hears {
    id: &'static str,
    voices: Vec<(Vec<f32>, u32, u32)>,
}
impl Diarizer for Hears {
    fn id(&self) -> &str {
        self.id
    }
    fn model(&self) -> &str {
        "fake-voices"
    }
    fn diarize(&self, _pcm: &[f32], progress: &mut dyn FnMut(f32)) -> Result<Diarization> {
        progress(1.0);
        Ok(Diarization {
            turns: self
                .voices
                .iter()
                .enumerate()
                .map(|(voice, (_, a, b))| Turn {
                    start_ms: *a,
                    end_ms: *b,
                    voice,
                })
                .collect(),
            voices: self
                .voices
                .iter()
                .map(|(print, a, b)| Voice {
                    print: print.clone(),
                    talk_ms: (b - a) as u64,
                    print_s: (b - a) as f32 / 1000.0,
                })
                .collect(),
        })
    }
    fn print(&self, _pcm: &[f32]) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
}

/// One person the diarizer heard as two voices is one speaker once Lake
/// knows them; and a memory labelled by an older diarizer is labelled again
/// by the new one, keeping the names given by hand.
#[test]
fn a_known_person_is_one_speaker_and_a_new_diarizer_labels_again() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let run = |dir: Option<&Path>, name: &str, hz: f32, d: &Hears| -> Result<std::path::PathBuf> {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: None,
            enricher: &FixedEnricher,
            diarizer: Some(d),
            embedder: None,
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        match dir {
            Some(dir) => {
                lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)?;
                Ok(dir.to_path_buf())
            }
            None => {
                let wav = tmp.path().join(name);
                write_wav_hz(&wav, hz);
                let m =
                    lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
                Ok(lib.find_dir(&m.id).unwrap())
            }
        }
    };
    let old = Hears {
        id: "fake",
        voices: vec![(vec![1.0, 0.0], 0, 700), (vec![0.0, 1.0], 700, 1500)],
    };
    let first = run(None, "one.wav", 440.0, &old)?;
    lake_core::edit::name_speaker(&lib, &index, &first, "S1", "Anna")?;

    // a later clip: Anna talking, someone else, Anna laughing (her print
    // only 0.8 like her own, and the diarizer made it a third voice)
    let split = Hears {
        id: "fake",
        voices: vec![
            (vec![1.0, 0.0], 0, 500),
            (vec![0.0, 1.0], 500, 1000),
            (vec![0.8, 0.6], 1000, 1500),
        ],
    };
    let second = run(None, "two.wav", 660.0, &split)?;
    let sp = lake_core::speakers::Speakers::read(&second)?.unwrap();
    let labels: Vec<&str> = sp.speakers.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Anna", "Speaker 1"]);
    assert_eq!(sp.speakers[0].talk_ms, 1000);
    assert!(sp.turns.iter().all(|t| t.voice < 2));

    // the same engine again: nothing to redo
    let before = std::fs::read(first.join("speakers.json"))?;
    run(Some(&first), "", 0.0, &old)?;
    assert_eq!(std::fs::read(first.join("speakers.json"))?, before);

    // a newer diarizer: the first memory is labelled again, Anna stays Anna
    // and is still taught once
    let newer = Hears {
        id: "fake-2",
        voices: vec![(vec![0.96, 0.28], 0, 700), (vec![0.0, 1.0], 700, 1500)],
    };
    assert!(!lake_core::pipeline::labelled_by(&first, "fake-2"));
    run(Some(&first), "", 0.0, &newer)?;
    assert!(lake_core::pipeline::labelled_by(&first, "fake-2"));
    let sp = lake_core::speakers::Speakers::read(&first)?.unwrap();
    assert_eq!(sp.speakers[0].label, "Anna");
    assert_eq!(sp.speakers[0].source, "user");
    assert_eq!(sp.speakers[1].label, "Speaker 1");
    let book = lake_core::speakers::VoiceBook::load(&lib.root)?;
    assert_eq!(book.voices.len(), 1);
    assert_eq!(book.voices[0].taught.len(), 1);
    assert!((book.voices[0].print[0] - 0.96).abs() < 1e-3);
    // ... and what it now teaches reaches the other memory, still one Anna
    let sp = lake_core::speakers::Speakers::read(&second)?.unwrap();
    let labels: Vec<&str> = sp.speakers.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Anna", "Speaker 1"]);
    Ok(())
}

/// What happened to a memory, as `(kind, by, data.field)`.
fn log(index: &Index) -> Vec<(String, String, String)> {
    index
        .events_after(0, 100)
        .unwrap()
        .into_iter()
        .map(|e| {
            let field = e.data["field"].as_str().unwrap_or("").to_string();
            (e.kind, e.by, field)
        })
        .collect()
}

/// The event log says what happened, once each, in order: Lake's own work,
/// then every change the person makes. Doing nothing adds nothing.
#[test]
fn the_event_log_tells_a_memorys_story() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let ev =
        |kind: &str, by: &str, field: &str| (kind.to_string(), by.to_string(), field.to_string());

    // imported without the sorting model: ready, with no labels yet
    let m = import(&lib, &index, None, &wav)?;
    let mut story = vec![
        ev("memory.imported", "lake", ""),
        ev("memory.transcribed", "lake", ""),
        ev("memory.ready", "lake", ""),
    ];
    assert_eq!(log(&index), story);
    let first = &index.events_after(0, 1)?[0];
    assert_eq!(first.memory_id.as_deref(), Some(m.id.as_str()));
    assert_eq!(first.data["source"], "file");

    // the same file again is the same memory: nothing happened
    import(&lib, &index, None, &wav)?;
    assert_eq!(log(&index), story);

    // the model arrives: it is ready once, but its labels changed
    let dir = lib.find_dir(&m.id).unwrap();
    let router = FixedRouter::new(&["reminder"]);
    let process = |router: &FixedRouter| {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(router),
            enricher: &FixedEnricher,
            diarizer: None,
            embedder: None,
        };
        let mut on = |_p: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)
    };
    process(&router)?;
    story.push(ev("memory.changed", "lake", "labels"));
    // a reminder now: the rule Lake ships with heard that and acted, once
    story.push(ev("action.ran", "rule:default.reminders", ""));
    assert_eq!(log(&index), story);
    // working on it again with nothing new to do says nothing
    process(&router)?;
    assert_eq!(log(&index), story);

    // the person's changes, and only real ones
    lake_core::edit::set_label(&lib, &index, None, &m.id, "research", Some(true))?;
    lake_core::edit::set_label(&lib, &index, None, &m.id, "research", Some(true))?;
    lake_core::edit::set_title(&lib, &index, &m.id, "Milk")?;
    lake_core::edit::set_title(&lib, &index, &m.id, "Milk")?;
    story.push(ev("memory.changed", "user", "label"));
    // research now: the rule that keeps the reading list heard that
    story.push(ev("action.ran", "rule:default.reading-list", ""));
    story.push(ev("memory.changed", "user", "title"));
    assert_eq!(log(&index), story);
    let label = &index.events_after(0, 100)?[5];
    assert_eq!(
        (&label.data["label"], &label.data["on"]),
        (&"research".into(), &true.into())
    );

    lake_core::edit::delete(&lib, &index, &m.id)?;
    lake_core::edit::delete(&lib, &index, &m.id)?;
    story.push(ev("memory.deleted", "user", ""));
    assert_eq!(log(&index), story);

    // the log is not derived from the files: a reindex keeps it
    index.rebuild(&lib)?;
    assert_eq!(log(&index), story);
    Ok(())
}

/// A to-do the person ticks is saved in the memory, shows in the note, is one
/// event, and is still ticked after Lake works the memory out again.
#[test]
fn a_ticked_todo_stays_ticked() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let router = FixedRouter::new(&["reminder"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    let dir = lib.find_dir(&m.id).unwrap();
    let todo = "call Anna about the gasket";
    assert_eq!(m.actions, [todo]);
    assert!(!m.is_done(todo));
    let note = || std::fs::read_to_string(dir.join("memory.md"));
    assert!(note()?.contains(&format!("- [ ] {todo}")));
    let events = index.last_event_seq()?;

    // by number, then the same again by text: one change, one event
    let m = lake_core::edit::set_done(&lib, &index, &m.id, "1", true)?;
    assert!(m.is_done(todo));
    lake_core::edit::set_done(&lib, &index, &m.id, todo, true)?;
    assert!(
        Library::read_memory(&dir)?.is_done(todo),
        "saved in memory.json"
    );
    assert!(note()?.contains(&format!("- [x] {todo}")));
    let new = index.events_after(events, 10)?;
    assert_eq!(new.len(), 1);
    assert_eq!(
        (new[0].kind.as_str(), new[0].by.as_str()),
        ("memory.changed", "user")
    );
    assert_eq!(
        new[0].data,
        serde_json::json!({ "field": "done", "todo": todo, "done": true })
    );

    // something that is not one of its to-dos is refused, and changes nothing
    for bad in ["2", "0", "buy a boat"] {
        let err = lake_core::edit::set_done(&lib, &index, &m.id, bad, true).unwrap_err();
        assert!(err.to_string().contains("has no to-do"), "{err}");
    }
    assert_eq!(index.events_after(events, 10)?.len(), 1);

    // Lake works the title, summary and to-dos out again: the tick is the person's
    let mut again = Library::read_memory(&dir)?;
    for stage in ["transcribe", "route", "enrich", "write"] {
        again.stages.remove(stage);
    }
    Library::write_memory(&dir, &again)?;
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
        diarizer: None,
        embedder: None,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert!(m.is_done(todo));
    assert!(note()?.contains(&format!("- [x] {todo}")));

    let m = lake_core::edit::set_done(&lib, &index, &m.id, todo, false)?;
    assert!(!m.is_done(todo));
    assert!(note()?.contains(&format!("- [ ] {todo}")));
    assert!(
        !std::fs::read_to_string(dir.join("memory.json"))?.contains("\"done\":"),
        "a memory with nothing ticked reads as before"
    );
    Ok(())
}

#[cfg(unix)]
fn hook(lib: &Library, event: &str, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = lib.hooks_dir().join(event).join(name);
    std::fs::write(&path, format!("#!/bin/sh\ncat >/dev/null\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// docs/HOOKS.md end to end: every event fires, answers are merged, a failure
/// is on record without failing the memory, and a resume tries only what failed.
#[cfg(unix)]
#[test]
fn hooks_fire_are_recorded_and_failed_ones_are_retried() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let count = tmp.path().join("count");
    let switch = tmp.path().join("works-now");
    let tick = format!("echo x >> '{}'", count.display());
    hook(
        &lib,
        "on-import",
        "10-in.sh",
        r#"printf '%s' '{"tags":["imported"]}'"#,
    );
    hook(
        &lib,
        "on-transcript",
        "10-words.sh",
        r#"printf '%s' '{"properties":{"heard":"yes"}}'"#,
    );
    hook(&lib, "on-memory", "10-ok.sh", &tick);
    hook(
        &lib,
        "on-memory",
        "20-flaky.sh",
        &format!(
            "{tick}; [ -e '{}' ] || {{ echo not yet >&2; exit 1; }}",
            switch.display()
        ),
    );
    let ticks = || {
        std::fs::read_to_string(&count)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };

    let router = FixedRouter::new(&["reminder"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    let dir = lib.find_dir(&m.id).unwrap();
    assert!(
        m.tags.contains(&"imported".to_string()),
        "on-import fired: {:?}",
        m.tags
    );
    assert_eq!(m.extra["heard"], "yes", "an on-transcript answer is merged");
    assert_eq!(ticks(), 2);
    // the failure is on record; the memory is whole
    assert_eq!(m.status(), "done");
    assert_eq!(m.stages["hooks"].state, "failed");
    assert_eq!(
        m.stages["hooks"].error.as_deref(),
        Some("20-flaky.sh exited 1: not yet")
    );
    assert!(m.runs["hook:on-memory/10-ok.sh"].ok);
    assert!(!m.runs["hook:on-memory/20-flaky.sh"].ok);
    let ran: Vec<(String, bool)> = index
        .events_after(0, 100)?
        .into_iter()
        .filter(|e| e.kind == "hook.ran")
        .map(|e| {
            (
                e.data["hook"].as_str().unwrap().to_string(),
                e.data["ok"] == true,
            )
        })
        .collect();
    assert_eq!(
        ran,
        [
            ("on-import/10-in.sh".to_string(), true),
            ("on-transcript/10-words.sh".to_string(), true),
            ("on-memory/10-ok.sh".to_string(), true),
            ("on-memory/20-flaky.sh".to_string(), false),
        ]
    );
    let listed = lake_core::hooks::installed(&lib, &index)?;
    assert_eq!(listed.len(), 4);
    let flaky = listed
        .iter()
        .find(|h| h.hook == "on-memory/20-flaky.sh")
        .unwrap();
    let last = flaky.last.as_ref().unwrap();
    assert!(!last.ok);
    assert_eq!(last.memory_id.as_deref(), Some(m.id.as_str()));

    // a resume runs the one that failed, and not the one that worked
    let resume = || {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(&router),
            enricher: &FixedEnricher,
            diarizer: None,
            embedder: None,
        };
        let mut on = |_p: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)
    };
    let m = resume()?;
    assert_eq!(ticks(), 3);
    assert_eq!(m.stages["hooks"].state, "failed");
    std::fs::write(&switch, "")?;
    let m = resume()?;
    assert_eq!(ticks(), 4);
    assert!(m.stage_done("hooks"));
    assert!(m.runs.values().all(|r| r.ok));
    // nothing left to do: nothing runs
    resume()?;
    assert_eq!(ticks(), 4);
    // it was ready once, however often its hooks were tried
    let ready = index.events_of("memory.ready", 10)?;
    assert_eq!(ready.len(), 1);
    Ok(())
}

/// An on-export hook that exits 2 holds the memory back from the notes
/// folder: when it is first exported, when it is edited, and on "export all".
#[cfg(unix)]
#[test]
fn an_on_export_hook_can_hold_a_memory_back() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let vault = tmp.path().join("vault");
    let mut cfg = lib.config()?;
    cfg.export.enabled = true;
    cfg.export.path = vault.to_string_lossy().into_owned();
    cfg.save(&lib.config_path())?;
    let notes = || {
        walkdir::WalkDir::new(&vault)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
            .count()
    };
    // holds back anything tagged "private"; the event on stdin says so
    let gate = hook(&lib, "on-export", "10-private.sh", "");
    std::fs::write(
        &gate,
        "#!/bin/sh\nif grep -q '\"private\"'; then exit 2; fi\n",
    )?;

    let router = FixedRouter::new(&["reminder"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    let dir = lib.find_dir(&m.id).unwrap();
    assert!(m.stage_done("export"));
    assert_eq!(notes(), 1, "not private: exported as always");

    // a second memory is private from the start: never written
    let wav2 = tmp.path().join("other.wav");
    write_wav_hz(&wav2, 880.0);
    hook(
        &lib,
        "on-import",
        "10-private.sh",
        r#"printf '%s' '{"tags":["private"]}'"#,
    );
    let p = import(&lib, &index, Some(&router), &wav2)?;
    assert_eq!(p.stages["export"].state, "held");
    assert_eq!(p.status(), "done");
    assert!(p.exports.is_empty());
    assert_eq!(notes(), 1);
    // an edit rewrites an exported note, but does not export a held one
    lake_core::edit::set_title(&lib, &index, &p.id, "Private thing")?;
    assert_eq!(notes(), 1);
    // "export all" asks the hook too
    let pdir = lib.find_dir(&p.id).unwrap();
    let mut pm = Library::read_memory(&pdir)?;
    let cfg = lib.config()?;
    let held = lake_core::pipeline::export_unless_held(&lib, &index, &cfg, &pdir, &mut pm, None)?;
    assert!(held.is_none());
    let mut first = Library::read_memory(&dir)?;
    let out = lake_core::pipeline::export_unless_held(&lib, &index, &cfg, &dir, &mut first, None)?;
    assert!(out.is_some());
    assert_eq!(notes(), 1);
    Ok(())
}

/// Rules hear a memory's events once it is whole: one waiting for
/// memory.imported sees the labels, and the import hands back the memory
/// as the rules left it.
#[test]
fn rules_run_when_the_pipeline_is_done_with_a_memory() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    std::fs::create_dir_all(lib.rules_dir())?;
    std::fs::write(
        lib.rules_dir().join("mine.toml"),
        r#"
        [[rule]]
        id = "early"
        when = ["memory.imported"]
        if = { all = [{ labels.has = "reminder" }, { event.source.is = "file" }] }
        then = [{ action = "tag.add", tag = "heard-{{ event.kind }}" }]

        [[rule]]
        id = "ready"
        if = { all = [{ source.is = "file" }, { duration.lt = "1m" }, { title.exists = true }] }
        then = [{ action = "tag.add", tag = "short" }]
        "#,
    )?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let router = FixedRouter::new(&["reminder"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    assert!(
        m.tags.contains(&"heard-memory.imported".to_string()),
        "{:?}",
        m.tags
    );
    assert!(m.tags.contains(&"short".to_string()), "{:?}", m.tags);
    let acted: Vec<&str> = m.runs.keys().map(String::as_str).collect();
    assert_eq!(
        acted,
        ["rule:default.reminders/1", "rule:early/1", "rule:ready/1"]
    );
    assert_eq!(
        index.cursor(lake_core::rules::CONSUMER)?,
        index.last_event_seq()?
    );
    Ok(())
}
