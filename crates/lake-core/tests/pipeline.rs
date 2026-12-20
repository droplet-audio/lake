//! The whole loop without a speech model: a fake recogniser, a generated WAV,
//! import, note, index, hooks, export, correction, reindex.
use std::path::Path;

use anyhow::Result;
use lake_core::engines::{
    Classifier, ClassifyInput, Engines, Enricher, Enrichment, Scored, Transcriber,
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
                },
                Voice {
                    print: vec![1.0, 0.0],
                    talk_ms: 700,
                },
            ],
        })
    }
    fn print(&self, _pcm: &[f32]) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
}

struct FixedClassifier(Vec<(String, String)>);
impl Classifier for FixedClassifier {
    fn id(&self) -> &str {
        "fixed"
    }
    fn classify(&self, _input: &ClassifyInput) -> Result<Vec<Scored>> {
        Ok(vec![
            Scored {
                category: "Note to self".into(),
                score: 0.7,
            },
            Scored {
                category: "Task".into(),
                score: 0.3,
            },
        ])
    }
    fn learn(&mut self, input: &ClassifyInput, category: &str) -> Result<()> {
        self.0.push((input.text.to_string(), category.to_string()));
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
    fn enrich(&self, t: &Transcript, _duration_ms: u64) -> Result<Enrichment> {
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

    let mut classifier = FixedClassifier(Vec::new());
    let mut stages = Vec::new();
    let m = {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            classifier: &mut classifier,
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
        };
        let mut on = |p: lake_core::pipeline::Progress| stages.push(p.stage);
        lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?
    };

    assert_eq!(m.duration_ms, 1500);
    assert_eq!(m.category.as_deref(), Some("Note to self"));
    assert_eq!(m.category_source.as_deref(), Some("lake"));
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

    // a correction teaches the classifier and re-exports without clobbering
    let m2 = lake_core::edit::set_category(&lib, &index, &mut classifier, &m.id, "Task")?;
    assert_eq!(m2.category.as_deref(), Some("Task"));
    assert_eq!(m2.category_source.as_deref(), Some("user"));
    assert_eq!(classifier.0.len(), 1);
    assert_eq!(classifier.0[0].1, "Task");
    assert_eq!(
        m2.exports.len(),
        1,
        "re-export must replace the record, not add one"
    );
    let exported2 = std::fs::read_to_string(&m2.exports[0].path)?;
    assert!(exported2.contains("category: Task"));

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
        classifier: &mut classifier,
        enricher: &FixedEnricher,
        diarizer: None,
    };
    let mut on2 = |_p: lake_core::pipeline::Progress| {};
    let m5 = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on2)?;
    assert_eq!(m5.title, "Milk, Anna, gasket");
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
    let mut classifier = FixedClassifier(Vec::new());
    let import = |name: &str, classifier: &mut FixedClassifier| -> Result<std::path::PathBuf> {
        let wav = tmp.path().join(name);
        write_wav(&wav);
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            classifier,
            enricher: &FixedEnricher,
            diarizer: Some(&FakeDiarizer),
        };
        let mut on = |_: lake_core::pipeline::Progress| {};
        let m = lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?;
        Ok(lib.find_dir(&m.id).unwrap())
    };
    let first = import("one.wav", &mut classifier)?;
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
    let second = import("two.wav", &mut classifier)?;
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

/// No speaker models: the memory is done without labels, and the speakers
/// stage runs by itself once a diarizer is there.
#[test]
fn speakers_wait_for_their_models() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::open_or_create(tmp.path().join("Lake"))?;
    let index = Index::open(&lib)?;
    let wav = tmp.path().join("memo.wav");
    write_wav(&wav);
    let mut classifier = FixedClassifier(Vec::new());
    let mut on = |_: lake_core::pipeline::Progress| {};
    let m = {
        let mut engines = Engines {
            transcriber: &FakeTranscriber,
            classifier: &mut classifier,
            enricher: &FixedEnricher,
            diarizer: None,
        };
        lake_core::pipeline::import_file(&lib, &index, &mut engines, &wav, &mut on)?
    };
    assert_eq!(m.status(), "done");
    assert!(!m.stage_done("speakers"));
    let dir = lib.find_dir(&m.id).unwrap();
    assert!(lake_core::speakers::Speakers::read(&dir)?.is_none());
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        classifier: &mut classifier,
        enricher: &FixedEnricher,
        diarizer: Some(&FakeDiarizer),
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
    let dir = lake_core::pipeline::ingest(&lib, &index, &wav, &mut on)?;
    let listed = index.list(10)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, "transcribing");
    assert_eq!(listed[0].duration_ms, 1500);
    assert_eq!(
        listed[0].source_name.as_deref(),
        Some("Droplet 2026-12-20 12.00.00.wav")
    );

    let mut classifier = FixedClassifier(Vec::new());
    let mut engines = Engines {
        transcriber: &FakeTranscriber,
        classifier: &mut classifier,
        enricher: &FixedEnricher,
        diarizer: None,
    };
    let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
    assert_eq!(m.status(), "done");
    assert_eq!(index.list(10)?[0].status, "done");
    Ok(())
}
