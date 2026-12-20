//! The pipeline: copy, decode, transcribe, speakers, enrich, write, export,
//! hooks.
//! Each stage is recorded in memory.json so a crash resumes at the boundary.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use lake_audio::{decode_file, normalize_rms, Audio};

use crate::engines::{ClassifyInput, Engines};
use crate::export::export_memory;
use crate::hooks;
use crate::index::Index;
use crate::library::{write_atomic, Library, MEMORY_MD, PEAKS_JSON};
use crate::markdown::{render, Flavor};
use crate::memory::{Memory, Source};
use crate::speakers::{self, Speakers, VoiceBook};
use crate::transcript::Transcript;

pub const STAGES: &[&str] = &[
    "copy",
    "decode",
    "transcribe",
    "speakers",
    "enrich",
    "write",
    "export",
    "hooks",
];
/// Target RMS level for the recogniser input.
pub const ASR_TARGET_DBFS: f32 = -20.0;
pub const PEAK_BUCKETS: usize = 1600;

#[derive(Debug, Clone)]
pub struct Progress {
    pub memory_id: String,
    pub stage: &'static str,
    /// 0..1 within the stage.
    pub fraction: f32,
    pub message: String,
}

pub type OnProgress<'a> = &'a mut dyn FnMut(Progress);

/// Import a file: create the memory, copy the source, run every stage.
pub fn import_file(
    lib: &Library,
    index: &Index,
    engines: &mut Engines,
    path: &Path,
    on: OnProgress,
) -> Result<Memory> {
    let dir = ingest(lib, index, path, on)?;
    process(lib, index, engines, &dir, on)
}

/// The stages that need no models: create the memory, copy the source in and
/// read it (length, waveform). The memory is in the library and the timeline
/// from here on; `process` runs the rest when the engines are ready.
pub fn ingest(lib: &Library, index: &Index, path: &Path, on: OnProgress) -> Result<PathBuf> {
    let id = ulid::Ulid::generate().to_string();
    let dir = lib.new_memory_dir(&id)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_else(|| "bin".into());
    let file = format!("source.{ext}");
    let source = Source {
        kind: "file".into(),
        original_name: path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string()),
        original_path: Some(path.to_string_lossy().into_owned()),
        file: Some(file.clone()),
        ..Default::default()
    };
    let mut m = Memory::new(id.clone(), source);
    m.title = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Memory")
        .to_string();
    for s in STAGES {
        m.mark(s, "pending", None);
    }
    on(Progress {
        memory_id: id.clone(),
        stage: "copy",
        fraction: 0.0,
        message: "Copying".into(),
    });
    std::fs::copy(path, dir.join(&file))
        .with_context(|| format!("copy {} into the library", path.display()))?;
    m.mark("copy", "done", None);
    Library::write_memory(&dir, &m)?;
    index.upsert(&dir, &m, None)?;
    decode_stage(index, &dir, &mut m, on)?;
    Ok(dir)
}

/// Reads the source: duration and waveform peaks. Returns the audio.
fn decode_stage(index: &Index, dir: &Path, m: &mut Memory, on: OnProgress) -> Result<Audio> {
    let src = Library::source_file(dir, m)
        .ok_or_else(|| anyhow::anyhow!("memory {} has no source audio", m.id))?;
    on(Progress {
        memory_id: m.id.clone(),
        stage: "decode",
        fraction: 0.0,
        message: "Reading audio".into(),
    });
    let a = decode_file(&src)?;
    m.duration_ms = a.duration_ms();
    let mono = a.mono();
    let peaks = lake_audio::peaks::peaks(&mono, a.sample_rate, PEAK_BUCKETS);
    write_atomic(
        &dir.join(PEAKS_JSON),
        serde_json::to_string(&peaks)?.as_bytes(),
    )?;
    m.mark("decode", "done", None);
    Library::write_memory(dir, m)?;
    index.upsert(dir, m, None)?;
    Ok(a)
}

/// Run the stages a memory still needs. Safe to call again after a crash.
pub fn process(
    lib: &Library,
    index: &Index,
    engines: &mut Engines,
    dir: &Path,
    on: OnProgress,
) -> Result<Memory> {
    let cfg = lib.config()?;
    let mut m = Library::read_memory(dir)?;
    let id = m.id.clone();
    let mut audio: Option<Audio> = None;
    let src = Library::source_file(dir, &m)
        .ok_or_else(|| anyhow::anyhow!("memory {} has no source audio", id))?;

    // decode
    if !m.stage_done("decode") {
        audio = Some(decode_stage(index, dir, &mut m, on)?);
    }

    // transcribe
    let mut transcript = Library::read_transcript(dir)?;
    if !m.stage_done("transcribe") || transcript.is_none() {
        let a = match audio.take() {
            Some(a) => a,
            None => decode_file(&src)?,
        };
        if m.duration_ms == 0 {
            m.duration_ms = a.duration_ms();
        }
        on(Progress {
            memory_id: id.clone(),
            stage: "transcribe",
            fraction: 0.0,
            message: "Transcribing".into(),
        });
        let pcm = speech_pcm(&a);
        audio = Some(a);
        let lang = if cfg.models.language == "auto" {
            None
        } else {
            Some(cfg.models.language.as_str())
        };
        let started = Instant::now();
        let mut report = |f: f32| {
            on(Progress {
                memory_id: id.clone(),
                stage: "transcribe",
                fraction: f,
                message: "Transcribing".into(),
            })
        };
        let t = match engines.transcriber.transcribe(&pcm, lang, &mut report) {
            Ok(t) => t,
            Err(e) => {
                m.mark("transcribe", "failed", Some(e.to_string()));
                Library::write_memory(dir, &m)?;
                index.upsert(dir, &m, None)?;
                return Err(e).context("transcription failed");
            }
        };
        m.provenance.transcriber = Some(engines.transcriber.id().to_string());
        m.provenance.transcriber_model = Some(engines.transcriber.model().to_string());
        m.provenance.transcribe_seconds = Some(started.elapsed().as_secs_f32());
        m.language = t.language.clone();
        Library::write_transcript(dir, &t)?;
        transcript = Some(t);
        m.mark("transcribe", "done", None);
        // a new transcript has no speakers yet
        m.stages.remove("speakers");
        Library::write_memory(dir, &m)?;
        index.upsert(dir, &m, transcript.as_ref())?;
        if cfg.hooks.enabled {
            let _ = hooks::run(
                lib,
                "on-transcript",
                dir,
                &m,
                Duration::from_secs(cfg.hooks.timeout_seconds),
            );
        }
    }
    let mut t: Transcript = transcript.unwrap_or_default();

    // speakers: who said what (waits, pending, until the models are there)
    if !m.stage_done("speakers") {
        if let Some(diarizer) = engines.diarizer {
            on(Progress {
                memory_id: id.clone(),
                stage: "speakers",
                fraction: 0.0,
                message: "Finding who spoke".into(),
            });
            let a = match audio.take() {
                Some(a) => a,
                None => decode_file(&src)?,
            };
            match speakers_stage(lib, dir, &m, &a, &mut t, diarizer, on) {
                Ok(sp) => {
                    m.provenance.diarizer = Some(diarizer.model().to_string());
                    m.provenance.diarize_seconds = Some(sp.seconds);
                    m.mark("speakers", "done", None);
                    // the note and any export show the speakers now
                    m.stages.remove("write");
                    if m.stage_done("export") && cfg.export.enabled {
                        m.stages.remove("export");
                    }
                }
                Err(e) => {
                    tracing::warn!("speakers: {e:#}");
                    m.mark("speakers", "failed", Some(format!("{e:#}")));
                }
            }
            Library::write_memory(dir, &m)?;
            index.upsert(dir, &m, Some(&t))?;
        }
    }

    // enrich: category, title, summary, actions
    if !m.stage_done("enrich") {
        on(Progress {
            memory_id: id.clone(),
            stage: "enrich",
            fraction: 0.0,
            message: "Labelling".into(),
        });
        let text = t.text();
        let input = ClassifyInput {
            text: &text,
            duration_ms: m.duration_ms,
            word_count: t.word_count(),
            speakers: t.speakers().len(),
        };
        if input.word_count == 0 {
            // Nothing was said: file it under "Other" (when configured) rather
            // than let the classifier guess from an empty string.
            if m.category_source.as_deref() != Some("user") {
                m.category = cfg
                    .categories
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case("other"))
                    .map(|c| c.name.clone());
                m.category_confidence = None;
                m.category_source = m.category.as_ref().map(|_| "lake".to_string());
            }
            m.summary = None;
            m.actions.clear();
        } else if m.category_source.as_deref() != Some("user") {
            match engines.classifier.classify(&input) {
                Ok(scores) => {
                    if let Some(best) = scores.first() {
                        m.category = Some(best.category.clone());
                        m.category_confidence = Some(best.score);
                        m.category_source = Some("lake".into());
                    }
                }
                Err(e) => tracing::warn!("classifier: {e}"),
            }
            m.provenance.classifier = Some(engines.classifier.id().to_string());
        }
        match engines.enricher.enrich(&t, m.duration_ms) {
            Ok(_) if input.word_count == 0 => {}
            Ok(e) => {
                if !e.title.trim().is_empty() {
                    m.title = e.title.trim().to_string();
                }
                m.summary = e.summary;
                m.actions = e.actions;
                for tag in e.tags {
                    if !m.tags.contains(&tag) {
                        m.tags.push(tag);
                    }
                }
                m.people = e.people;
                m.provenance.enricher = Some(engines.enricher.id().to_string());
            }
            Err(e) => tracing::warn!("enricher: {e}"),
        }
        m.mark("enrich", "done", None);
        Library::write_memory(dir, &m)?;
    }

    // write: memory.md + index
    if !m.stage_done("write") {
        write_note(dir, &m, Some(&t))?;
        m.mark("write", "done", None);
        Library::write_memory(dir, &m)?;
        index.upsert(dir, &m, Some(&t))?;
    }

    // export (optional, never fatal)
    if !m.stage_done("export") {
        if cfg.export.enabled {
            on(Progress {
                memory_id: id.clone(),
                stage: "export",
                fraction: 0.0,
                message: "Writing to your notes".into(),
            });
            match export_memory(dir, &cfg.export, &mut m, Some(&t)) {
                Ok(_) => m.mark("export", "done", None),
                Err(e) => {
                    tracing::warn!("export: {e}");
                    m.mark("export", "failed", Some(e.to_string()));
                }
            }
        } else {
            m.mark("export", "done", None);
        }
        Library::write_memory(dir, &m)?;
    }

    // hooks
    if !m.stage_done("hooks") {
        if cfg.hooks.enabled {
            let results = hooks::run(
                lib,
                "on-memory",
                dir,
                &m,
                Duration::from_secs(cfg.hooks.timeout_seconds),
            );
            for r in &results {
                if let Err(e) = hooks::result_ok(r) {
                    tracing::warn!("hook: {e}");
                }
            }
            if hooks::apply(&mut m, &results) {
                write_note(dir, &m, Some(&t))?;
                index.upsert(dir, &m, Some(&t))?;
            }
        }
        m.mark("hooks", "done", None);
        Library::write_memory(dir, &m)?;
    }
    index.upsert(dir, &m, Some(&t))?;
    on(Progress {
        memory_id: id,
        stage: "hooks",
        fraction: 1.0,
        message: "Done".into(),
    });
    Ok(m)
}

/// The 16 kHz mono the recogniser and the diarizer hear.
pub fn speech_pcm(a: &Audio) -> Vec<f32> {
    let mut pcm = a.mono_16k();
    normalize_rms(&mut pcm, ASR_TARGET_DBFS);
    pcm
}

/// A clip from a Droplet: two microphones, MIC1 (top) left, MIC2 right.
pub fn is_droplet(m: &Memory, a: &Audio) -> bool {
    a.channels.len() == 2
        && (m.source.kind == "droplet"
            || m.source.device_serial.is_some()
            || m.source
                .original_name
                .as_deref()
                .map(|n| n.starts_with("Droplet "))
                .unwrap_or(false))
}

/// Least clean speech (seconds) a "Me" found by the microphones must have
/// before it teaches the wearer's voice print.
const ENROL_MIN_S: f32 = 4.0;

fn speakers_stage(
    lib: &Library,
    dir: &Path,
    m: &Memory,
    a: &Audio,
    t: &mut Transcript,
    diarizer: &dyn speakers::Diarizer,
    on: OnProgress,
) -> Result<Speakers> {
    let started = Instant::now();
    let pcm = speech_pcm(a);
    let id = m.id.clone();
    let mut report = |f: f32| {
        on(Progress {
            memory_id: id.clone(),
            stage: "speakers",
            fraction: f * 0.95,
            message: "Finding who spoke".into(),
        })
    };
    let d = diarizer.diarize(&pcm, &mut report)?;
    let cues = if is_droplet(m, a) {
        let top = lake_audio::resample::resample(&a.channels[0], a.sample_rate, 16_000);
        let bottom = lake_audio::resample::resample(&a.channels[1], a.sample_rate, 16_000);
        Some(speakers::wearer_cues(&top, &bottom, &d))
    } else {
        None
    };
    let mut book = VoiceBook::load(&lib.root)?;
    // names the user gave before stay
    let previous = Speakers::read(dir).ok().flatten();
    let mut sp = speakers::label(&d, cues.as_deref(), &book, diarizer.id(), diarizer.model());
    if let Some(prev) = &previous {
        keep_user_names(&mut sp, prev);
    }
    // The microphones are sure who the wearer is: that teaches the wearer's
    // voice print, so phone recordings and imports find "Me" too.
    let mut learned = false;
    for s in &sp.speakers {
        if s.source == "wearer-mics" && s.talk_ms as f32 / 1000.0 >= ENROL_MIN_S {
            book.learn(Some(speakers::ME), "Me", &s.print);
            learned = true;
        }
    }
    if learned {
        book.save(&lib.root)?;
    }
    sp.seconds = started.elapsed().as_secs_f32();
    speakers::apply(t, &sp);
    sp.write(dir)?;
    Library::write_transcript(dir, t)?;
    Ok(sp)
}

/// After a re-run, a speaker the user had named keeps its name when the new
/// voice is the same one (same voice print).
fn keep_user_names(sp: &mut Speakers, prev: &Speakers) {
    for old in prev.speakers.iter().filter(|s| s.source == "user") {
        let best = sp
            .speakers
            .iter_mut()
            .filter(|s| s.source != "user")
            .map(|s| (speakers::cosine(&s.print, &old.print), s))
            .filter(|(c, _)| *c >= 0.8)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, s)) = best {
            s.label = old.label.clone();
            s.voice_id = old.voice_id.clone();
            s.source = "user".into();
        }
    }
}

pub fn write_note(dir: &Path, m: &Memory, t: Option<&Transcript>) -> Result<()> {
    let audio = m.source.file.as_deref();
    let text = render(m, t, audio, Flavor::Markdown);
    write_atomic(&dir.join(MEMORY_MD), text.as_bytes())
}
