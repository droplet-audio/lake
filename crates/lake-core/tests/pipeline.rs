//! The whole loop without a speech model: a fake recogniser, a generated WAV,
//! import, routing, note, index, hooks, export, corrections, reindex.
use std::path::Path;

use anyhow::Result;
use lake_core::engines::{
    Engines, EnrichInput, Enricher, Enrichment, Evidence, LabelScore, RouteInput, Routed, Router,
    TimeRange, Transcriber,
};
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
                let on = self.on.contains(&l.id);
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

    let router = FixedRouter::new(&["reminder", "list"]);
    let mut stages = Vec::new();
    let m = {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(&router),
            enricher: &FixedEnricher,
        };
        let mut on = |p: lake_core::pipeline::Progress| stages.push(p.stage);
        lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?
    };

    assert_eq!(m.duration_ms, 1500);
    assert_eq!(m.labels, ["reminder", "list"]);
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
    assert!(note.contains("\nlabels: [reminder, list]\n"), "{note}");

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
    assert_eq!(index.list(10)?[0].labels, ["reminder", "list"]);
    let counts = index.label_counts()?;
    assert_eq!(counts.len(), lake_core::labels::LABELS.len());
    assert!(counts.contains(&("list".into(), 1)) && counts.contains(&("idea".into(), 0)));

    // a correction teaches the router and re-exports without clobbering
    let m2 = lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "list", Some(false))?;
    assert_eq!(m2.labels, ["reminder"]);
    assert_eq!(m2.labels_by(), Some("user"));
    assert_eq!(
        *router.taught.lock().unwrap(),
        [(m.id.clone(), "list".to_string(), Some(false))]
    );
    // confirming what Lake said is no lesson: the example is dropped, not added
    let m2b =
        lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "reminder", Some(true))?;
    assert_eq!(m2b.labels, ["reminder"]);
    assert_eq!(
        router.taught.lock().unwrap().last().unwrap(),
        &(m.id.clone(), "reminder".to_string(), None)
    );
    let m2 = lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "idea", Some(true))?;
    assert_eq!(m2.labels, ["reminder", "idea"]);
    assert!(lake_core::edit::set_label(&lib, &index, None, &m.id, "bogus", Some(true)).is_err());
    assert_eq!(index.list(10)?[0].labels, ["reminder", "idea"]);
    assert_eq!(
        m2.exports.len(),
        1,
        "re-export must replace the record, not add one"
    );
    let exported2 = std::fs::read_to_string(&m2.exports[0].path)?;
    assert!(
        exported2.contains("labels: [reminder, idea]"),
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
    };
    let mut on2 = |_p: lake_core::pipeline::Progress| {};
    let m5 = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on2)?;
    assert_eq!(m5.title, "Milk, Anna, gasket");
    assert_eq!(m5.labels, ["reminder", "idea"]);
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

/// A clip that is only TV or radio keeps no people and no action items (the
/// enricher would list a film's characters); TV drama that Lake also calls a
/// conversation keeps its actions but not the names; a user's override survives
/// a later re-route.
#[test]
fn media_is_quiet_and_overrides_stick() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("tv.wav");
    write_wav(&wav);

    let router = FixedRouter::new(&["media"]);
    let m = import(&lib, &index, Some(&router), &wav)?;
    assert_eq!(m.labels, ["media"]);
    assert!(m.people.is_empty(), "{:?}", m.people);
    assert!(m.actions.is_empty(), "{:?}", m.actions);

    // Lake hears both (TV drama reads like talk): the actions stay, the names go
    let both = FixedRouter::new(&["conversation", "media"]);
    let wav2 = tmp.path().join("drama.wav");
    write_wav(&wav2);
    let d = import(&lib, &index, Some(&both), &wav2)?;
    assert_eq!(d.labels, ["conversation", "media"]);
    assert!(d.people.is_empty(), "{:?}", d.people);
    assert_eq!(d.actions.len(), 1);

    // the user says it was a conversation with the TV on
    let m = lake_core::edit::set_label(
        &lib,
        &index,
        Some(&router),
        &m.id,
        "conversation",
        Some(true),
    )?;
    assert_eq!(m.labels, ["conversation", "media"]);

    // routing again (say, after a better model) keeps what the user said
    let dir = lib.find_dir(&m.id).unwrap();
    let mut mm = Library::read_memory(&dir)?;
    mm.mark("route", "pending", None);
    Library::write_memory(&dir, &mm)?;
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        router: Some(&router),
        enricher: &FixedEnricher,
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.labels, ["conversation", "media"]);
    // handing the label back to Lake removes it again
    let m = lake_core::edit::set_label(&lib, &index, Some(&router), &m.id, "conversation", None)?;
    assert_eq!(m.labels, ["media"]);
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
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.labels, ["reminder"]);
    assert_eq!(index.list(5)?[0].labels, ["reminder"]);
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
    let dir = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?;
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
    write_wav(&named);

    let old = FixedRouter::new(&["conversation"]);
    let run = |router: &FixedRouter, dir: &Path| {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            router: Some(router),
            enricher: &PartsEnricher,
        };
        let mut on = |_p: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(&lib, &index, &mut engines, dir, &mut on)
    };
    let mut on = |_p: lake_core::pipeline::Progress| {};
    let dir = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?;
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

    let dir2 = lake_core::pipeline::ingest(&lib, &index, &named, &mut on)?;
    let m2 = run(&old, &dir2)?;
    lake_core::edit::set_title(&lib, &index, &m2.id, "Film night")?;

    // the same router again: nothing to do
    let again = run(&old, &dir)?;
    assert_eq!(serde_json::to_string(&again)?, serde_json::to_string(&m)?);

    let mut new = FixedRouter::new(&["media"]);
    new.id = "fixed-router-2";
    new.media = vec![TimeRange {
        start_ms: 0,
        end_ms: 1500,
    }];
    let m = run(&new, &dir)?;
    assert_eq!(m.provenance.router.as_deref(), Some("fixed-router-2"));
    assert_eq!(m.labels, ["media"]);
    assert_eq!(m.media_parts, new.media);
    assert_eq!(m.title, "1 media parts");
    assert!(m.actions.is_empty(), "{:?}", m.actions);
    for s in lake_core::pipeline::STAGES {
        assert!(m.stage_done(s), "stage {s} not done: {:?}", m.stages);
    }
    let note = std::fs::read_to_string(dir.join("memory.md"))?;
    assert!(
        note.contains("1 media parts") && note.contains("labels: [media]"),
        "{note}"
    );
    assert_eq!(index.search("media parts", 10)?.len(), 1);

    let m2 = run(&new, &dir2)?;
    assert_eq!(m2.labels, ["media"]);
    assert_eq!(m2.title, "Film night", "a title typed by hand stays");
    Ok(())
}
