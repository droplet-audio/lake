//! The pipeline: copy, decode, transcribe, enrich, write, export, hooks.
//! Each stage is recorded in memory.json so a crash resumes at the boundary.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use lake_audio::{decode_file, normalize_rms, Audio, PrepOptions, Prepared};

use crate::config::Config;
use crate::engines::{Engines, EnrichInput, RouteInput, Routed};
use crate::export::export_memory;
use crate::hooks;
use crate::index::Index;
use crate::library::{write_atomic, Library, MEMORY_MD, PEAKS_JSON};
use crate::markdown::{render, Flavor};
use crate::memory::{Memory, Source};
use crate::transcript::Transcript;

pub const STAGES: &[&str] = &[
    "copy",
    "decode",
    "transcribe",
    "route",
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
    m.infer_start(&jiff::tz::TimeZone::system());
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

/// The 16 kHz mono track every listener gets (recogniser, VAD, speaker
/// labels): the source cleaned by `lake_audio::prep` as `[audio]` in
/// lake.toml says, then brought to `ASR_TARGET_DBFS`. Same length and
/// timing as the source, so word times point into `source.*` unchanged.
pub fn asr_input(a: &Audio, m: &Memory, cfg: &Config) -> Prepared {
    let mut p = lake_audio::prepare(a, &prep_options(m, cfg));
    normalize_rms(&mut p.pcm_16k, ASR_TARGET_DBFS);
    p
}

/// `[audio]` settings for this memory. The two-mic merge is only for a
/// Droplet clip, whose channels are two matched mics 38 mm apart; any other
/// stereo file (a podcast, a phone's stereo memo) is averaged as before.
pub fn prep_options(m: &Memory, cfg: &Config) -> PrepOptions {
    let c = &cfg.audio;
    if !c.clean {
        return PrepOptions::off();
    }
    PrepOptions {
        dehum: c.remove_hum,
        highpass_hz: c.highpass_hz.max(0.0),
        two_mic: c.merge_mics && m.source.is_droplet(),
        denoise: c.denoise,
        denoise_floor_db: -c.denoise_max_db.abs(),
    }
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
    // memories from before Lake read a Droplet clip's time from its name
    if m.infer_start(&jiff::tz::TimeZone::system()) {
        Library::write_memory(dir, &m)?;
    }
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
        let prepared = asr_input(&a, &m, &cfg);
        m.provenance.audio_prep = Some(prepared.report.clone());
        let pcm = prepared.pcm_16k;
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
    let t: Transcript = transcript.unwrap_or_default();

    // route: what the memory is (conversation, reminder, idea, ...)
    let mut rerouted = false;
    if let Some(router) = engines.router {
        if m.stage_done("route") && !sorted_by(&m, router.id()) {
            // sorted by an older router: this one's verdict replaces it
            // (labels set by hand stay, as always)
            m.stages.remove("route");
        }
    }
    if !m.stage_done("route") {
        match engines.router {
            Some(router) => {
                on(Progress {
                    memory_id: id.clone(),
                    stage: "route",
                    fraction: 0.0,
                    message: "Sorting".into(),
                });
                let started = Instant::now();
                let routed = if t.word_count() == 0 {
                    // Nothing was said: no label fits, and none is guessed.
                    Ok(Routed::default())
                } else {
                    router.route(&RouteInput {
                        transcript: &t,
                        duration_ms: m.duration_ms,
                    })
                };
                match routed {
                    Ok(routed) => {
                        m.routing = routed.scores;
                        m.media_parts = routed.media;
                        m.settle_labels();
                        m.provenance.router = Some(router.id().to_string());
                        m.provenance.route_ms = Some(started.elapsed().as_secs_f32() * 1000.0);
                        // the one category of the old classifier ends here
                        m.category = None;
                        m.category_confidence = None;
                        m.category_source = None;
                        m.provenance.classifier = None;
                        if m.stage_done("write") {
                            // An older memory sorted after the fact. Its title,
                            // summary and action items depend on which parts
                            // are media, so they are worked out again.
                            m.stages.remove("enrich");
                            m.stages.remove("write");
                            rerouted = true;
                        }
                        m.mark("route", "done", None);
                        Library::write_memory(dir, &m)?;
                    }
                    // Not fatal, and not "failed": the memory is complete without
                    // labels, and the stage runs again next time.
                    Err(e) => tracing::warn!("router: {e:#}"),
                }
            }
            None => {
                if !m.stages.contains_key("route") {
                    m.mark("route", "pending", None);
                    Library::write_memory(dir, &m)?;
                }
            }
        }
    }

    // enrich: title, summary, actions
    if !m.stage_done("enrich") {
        on(Progress {
            memory_id: id.clone(),
            stage: "enrich",
            fraction: 0.0,
            message: "Labelling".into(),
        });
        let words = t.word_count();
        // a title typed by hand stays (older memories: the correction log knows)
        if m.title_by.is_none() && index.has_correction(&id, "title")? {
            m.title_by = Some("user".into());
        }
        let own_title = m.title_by.as_deref() == Some("user");
        if words == 0 {
            m.summary = None;
            m.actions.clear();
            m.people.clear();
            if !own_title && m.source.is_droplet() {
                // "Droplet 2026-12-20 11.19.23" says nothing the date beside it
                // does not; a file the user named keeps its name.
                m.title = NO_SPEECH_TITLE.into();
            }
        }
        let quiet = m.quiet_parts();
        match engines.enricher.enrich(&EnrichInput {
            transcript: &t,
            duration_ms: m.duration_ms,
            media: &quiet,
        }) {
            Ok(_) if words == 0 => {}
            Ok(e) => {
                if !own_title && !e.title.trim().is_empty() {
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
                quiet_media(&mut m);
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
        if rerouted {
            // also the exported copy, if there is one
            refresh_outputs(lib, index, dir, &mut m, Some(&t))?;
        }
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

/// Whether the memory's labels are the work of the router `id`.
pub fn sorted_by(m: &Memory, id: &str) -> bool {
    m.provenance.router.as_deref() == Some(id)
}

/// Title of a Droplet clip in which nothing was said.
pub const NO_SPEECH_TITLE: &str = "No speech";

/// Media the router did not mark part by part: the user said "media" by hand
/// (or an older router sorted the clip). All of it is then someone else's
/// words, so its names go, unless the user also said it was a conversation,
/// and its action items go unless it is a conversation too. Where the router
/// marked the media parts, the enricher has already left them out.
pub fn quiet_media(m: &mut Memory) {
    let media = m.labels.iter().any(|l| l == "media");
    if !media || !m.media_parts.is_empty() {
        return;
    }
    let talk = m.labels.iter().any(|l| l == "conversation");
    if m.label_overrides.get("conversation") != Some(&true) {
        m.people.clear();
    }
    if !talk {
        m.actions.clear();
    }
}

/// After a memory changed outside the pipeline's own stages (an edit, a late
/// route): rewrite the note, re-export it if it was exported, update the index.
pub fn refresh_outputs(
    lib: &Library,
    index: &Index,
    dir: &Path,
    m: &mut Memory,
    t: Option<&Transcript>,
) -> Result<()> {
    write_note(dir, m, t)?;
    let cfg = lib.config()?;
    if cfg.export.enabled && m.stage_done("export") {
        if let Err(e) = export_memory(dir, &cfg.export, m, t) {
            tracing::warn!("re-export: {e:#}");
        }
    }
    Library::write_memory(dir, m)?;
    index.upsert(dir, m, t)?;
    Ok(())
}

pub fn write_note(dir: &Path, m: &Memory, t: Option<&Transcript>) -> Result<()> {
    let audio = m.source.file.as_deref();
    let text = render(m, t, audio, Flavor::Markdown);
    write_atomic(&dir.join(MEMORY_MD), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(kind: &str, name: Option<&str>, path: Option<&str>) -> Memory {
        Memory::new(
            "x".into(),
            Source {
                kind: kind.into(),
                original_name: name.map(String::from),
                original_path: path.map(String::from),
                ..Default::default()
            },
        )
    }

    #[test]
    fn only_droplet_clips_get_the_two_mic_merge() {
        let cfg = Config::default();
        let synced = mem(
            "file",
            Some("Droplet 2026-12-20 11.44.34.flac"),
            Some("/Users/a/Lake/droplet/2CE413F1A9BF090D/Droplet 2026-12-20 11.44.34.flac"),
        );
        assert!(prep_options(&synced, &cfg).two_mic);
        assert!(prep_options(&mem("droplet", None, None), &cfg).two_mic);
        let podcast = mem(
            "file",
            Some("episode.mp3"),
            Some("/Users/a/Downloads/episode.mp3"),
        );
        let o = prep_options(&podcast, &cfg);
        assert!(!o.two_mic && o.dehum && o.denoise);
    }

    #[test]
    fn clean_off_is_the_old_path() {
        let mut cfg = Config::default();
        cfg.audio.clean = false;
        let a = Audio {
            sample_rate: 16_000,
            channels: vec![
                (0..32_000u64)
                    .map(|i| ((i * 7919) % 200) as f32 / 1e4 - 0.01)
                    .collect(),
                (0..32_000u64)
                    .map(|i| ((i * 104_729) % 200) as f32 / 1e4 - 0.01)
                    .collect(),
            ],
        };
        let m = mem("droplet", None, None);
        let mut old = a.mono_16k();
        normalize_rms(&mut old, ASR_TARGET_DBFS);
        assert_eq!(asr_input(&a, &m, &cfg).pcm_16k, old);
        // and the cleaned track keeps the length, so word times still line up
        assert_eq!(
            asr_input(&a, &m, &Config::default()).pcm_16k.len(),
            old.len()
        );
    }
}
