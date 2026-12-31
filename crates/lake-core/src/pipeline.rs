//! The pipeline: copy, decode, transcribe, speakers, enrich, write, export,
//! hooks.
//! Each stage is recorded in memory.json so a crash resumes at the boundary.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use lake_audio::{normalize_rms, Audio, PrepOptions, Prepared};

use crate::config::Config;
use serde_json::json;

use crate::engines::{Engines, EnrichInput, RouteInput, Routed};
use crate::events::{
    BY_LAKE, HOOK_RAN, MEMORY_CHANGED, MEMORY_IMPORTED, MEMORY_READY, MEMORY_TRANSCRIBED,
};
use crate::export::export_memory;
use crate::hooks;
use crate::index::Index;
use crate::library::{decode as decode_file, write_atomic, Library, MEMORY_MD, PEAKS_JSON};
use crate::markdown::{render, Flavor};
use crate::memory::{Memory, Source};
use crate::speakers::{self, Speakers, VoiceBook};
use crate::transcript::Transcript;

pub const STAGES: &[&str] = &[
    "copy",
    "decode",
    "transcribe",
    "speakers",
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
    let dir = ingest(lib, index, path, on)?.dir;
    process(lib, index, engines, &dir, on)
}

/// What `ingest` did with a file.
#[derive(Debug, Clone)]
pub struct Ingested {
    /// The memory's folder.
    pub dir: PathBuf,
    /// The same audio was in the library already: `dir` is the memory it
    /// became then, and nothing was added.
    pub duplicate: bool,
}

/// Record the hash of every source that has none yet (memories made before
/// Lake kept one), so importing one of those files again is recognised too.
/// Reads each such source once; returns how many it filled in.
pub fn backfill_source_hashes(index: &Index) -> Result<usize> {
    let mut n = 0;
    for (id, dir) in index.without_source_sha256()? {
        let dir = PathBuf::from(dir);
        let Ok(mut m) = Library::read_memory(&dir) else {
            continue;
        };
        if m.source.sha256.is_none() {
            let Some(src) = Library::source_file(&dir, &m) else {
                continue; // no audio kept: nothing to compare a new file with
            };
            m.source.sha256 = Some(crate::library::sha256_file(&src)?);
            Library::write_memory(&dir, &m)?;
        }
        if let Some(sha) = &m.source.sha256 {
            index.set_source_sha256(&id, sha)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Cut the transcripts of memories an older Lake indexed into passages, so
/// search finds the moments in them too. Reads each such memory once;
/// returns how many it read.
pub fn backfill_passages(index: &Index) -> Result<usize> {
    let mut n = 0;
    for (_, dir) in index.without_passages()? {
        let dir = PathBuf::from(dir);
        let Ok(m) = Library::read_memory(&dir) else {
            continue;
        };
        let t = Library::read_transcript(&dir).ok().flatten();
        index.upsert(&dir, &m, t.as_ref())?;
        n += 1;
    }
    Ok(n)
}

/// The stages that need no models: create the memory, copy the source in and
/// read it (length, waveform). The memory is in the library and the timeline
/// from here on; `process` runs the rest when the engines are ready.
///
/// Importing is idempotent: a file whose bytes are already a memory in the
/// library (dropped twice, synced twice, picked again next week) gives that
/// memory back instead of a second one. A deleted memory does not count.
pub fn ingest(lib: &Library, index: &Index, path: &Path, on: OnProgress) -> Result<Ingested> {
    let sha256 = crate::library::sha256_file(path)?;
    if let Some((_, dir)) = index.find_by_source_sha256(&sha256)? {
        let dir = PathBuf::from(dir);
        if dir.join(crate::library::MEMORY_JSON).exists() {
            return Ok(Ingested {
                dir,
                duplicate: true,
            });
        }
    }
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
        sha256: Some(sha256),
        ..Default::default()
    };
    let mut m = Memory::new(id.clone(), source);
    // a clip Lake copied from a Droplet: its device and when it was recorded
    if let Some(note) = crate::clip_note::ClipNote::read(path) {
        note.apply(&mut m);
    }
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
    // Until memory.json is written the folder is not a memory: a copy that
    // fails (disk full, file gone) must not leave a nameless folder behind.
    let copied = crate::library::copy(path, &dir.join(&file))
        .with_context(|| format!("copy {} into the library", path.display()))
        .and_then(|_| {
            m.mark("copy", "done", None);
            Library::write_memory(&dir, &m)
        });
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    index.upsert(&dir, &m, None)?;
    keep_original(&dir, &m);
    decode_stage(index, &dir, &mut m, on)?;
    let cfg = lib.config()?;
    if !run_hooks(lib, index, &cfg, "on-import", None, &dir, &mut m)?.is_empty() {
        Library::write_memory(&dir, &m)?;
        index.upsert(&dir, &m, None)?;
    }
    let source = if m.source.is_droplet() {
        "droplet"
    } else {
        "file"
    };
    index.emit(
        MEMORY_IMPORTED,
        Some(&id),
        BY_LAKE,
        json!({ "source": source }),
    )?;
    Ok(Ingested {
        dir,
        duplicate: false,
    })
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

/// A Droplet clip's own bytes move into its memory's folder, so the folder
/// holds every file of the clip. The memory is whole without them (they stay
/// where the sync put them), so a failure is a warning and the next run
/// tries again.
fn keep_original(dir: &Path, m: &Memory) {
    if let Err(e) = crate::clip_note::keep_original(dir, m) {
        tracing::warn!("the Droplet's original of {}: {e:#}", m.id);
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
    // a memory that was ready before and is worked on again (a newer router,
    // a late model) says so only if its labels come out different
    let ready_before = m.stage_done("hooks").then(|| m.labels.clone());
    // memories from before Lake read a Droplet clip's time from its name
    if m.infer_start(&jiff::tz::TimeZone::system()) {
        Library::write_memory(dir, &m)?;
    }
    // and from before it kept where the button was pressed: the note says it too
    if crate::clip_note::ClipNote::fill_press(&mut m) {
        m.stages.remove("write");
        Library::write_memory(dir, &m)?;
    }
    // an import that was stopped before the Droplet's own bytes moved into
    // the memory's folder
    keep_original(dir, &m);
    let mut audio: Option<Audio> = None;
    // the prepared 16 kHz track, kept so the speaker stage hears exactly
    // what the recogniser heard
    let mut speech: Option<Vec<f32>> = None;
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
        speech = Some(pcm);
        m.mark("transcribe", "done", None);
        // a new transcript has no speakers yet
        m.stages.remove("speakers");
        Library::write_memory(dir, &m)?;
        index.upsert(dir, &m, transcript.as_ref())?;
        index.emit(MEMORY_TRANSCRIBED, Some(&id), BY_LAKE, json!({}))?;
        if !run_hooks(lib, index, &cfg, "on-transcript", None, dir, &mut m)?.is_empty() {
            Library::write_memory(dir, &m)?;
        }
    }
    let mut t: Transcript = transcript.unwrap_or_default();

    // speakers: who said what (waits, pending, until the models are there)
    if let Some(diarizer) = engines.diarizer {
        if m.stage_done("speakers") && !labelled_by(dir, diarizer.id()) {
            // labelled by an older diarizer: this one's verdict replaces it
            // (names given by hand stay, see `keep_user_names`)
            m.stages.remove("speakers");
        }
    }
    let mut book_changed = false;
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
            let pcm = match speech.take() {
                Some(p) => p,
                None => asr_input(&a, &m, &cfg).pcm_16k,
            };
            match speakers_stage(lib, dir, &m, &a, &pcm, &mut t, diarizer, on) {
                Ok((sp, taught)) => {
                    book_changed = taught;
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
    if book_changed {
        // What this memory taught (the wearer's voice from the microphones,
        // a named speaker heard afresh) changes who the others hear.
        let _lock = speakers::book_lock();
        let book = VoiceBook::load(&lib.root)?;
        for other in lib.memory_dirs() {
            if other != dir {
                if let Err(e) = crate::edit::relabel_with_book(lib, index, &other, &book) {
                    tracing::warn!("speaker names in {}: {e:#}", other.display());
                }
            }
        }
    }

    // route: what the memory is (memory, conversation, reminder)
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
                    // Nothing was said: it is a memory, and nothing more.
                    Ok(Routed::nothing_said())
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
                        if m.stage_done("enrich") {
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
        // nor does one a rule set give way to Lake's own guess
        let own_title = matches!(m.title_by.as_deref(), Some("user" | "rule"));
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
            press_ms: m.pressed_at(),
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
            match export_unless_held(lib, index, &cfg, dir, &mut m, Some(&t)) {
                Ok(Some(_)) => m.mark("export", "done", None),
                Ok(None) => m.mark("export", "held", None),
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

    // hooks: every on-memory script the first time; after a failure (a
    // resume), only the scripts that failed, whichever event they belong to
    if !m.stage_done("hooks") {
        let first = m.stages.get("hooks").is_none_or(|s| s.state != "failed");
        let mut ran = 0;
        if first {
            ran += run_hooks(lib, index, &cfg, "on-memory", None, dir, &mut m)?.len();
        } else {
            for (event, script) in hooks::failed(lib, &m) {
                let one = [script];
                ran += run_hooks(lib, index, &cfg, &event, Some(&one), dir, &mut m)?.len();
            }
            hooks::forget_removed(lib, &mut m);
        }
        if ran > 0 {
            write_note(dir, &m, Some(&t))?;
        }
        match hooks::first_failure(&m) {
            Some(why) => m.mark("hooks", "failed", Some(why)),
            None => m.mark("hooks", "done", None),
        }
        Library::write_memory(dir, &m)?;
        if first {
            index.emit(MEMORY_READY, Some(&id), BY_LAKE, json!({}))?;
        }
    }
    index.upsert(dir, &m, Some(&t))?;
    // so the memory is found by what it means too; without the model it is
    // found by its words, and gets its vectors when the model is there
    if let Some(embedder) = engines.embedder {
        if let Err(e) = index.embed_passages(embedder, Some(&id), &mut |_, _| {}) {
            tracing::warn!("vectors for search: {e:#}");
        }
    }
    if ready_before.is_some_and(|before| before != m.labels) {
        index.emit(
            MEMORY_CHANGED,
            Some(&id),
            BY_LAKE,
            json!({ "field": "labels" }),
        )?;
    }
    // the memory is whole: rules now hear everything that happened to it
    if crate::rules::settle(lib, index) {
        m = Library::read_memory(dir)?;
    }
    on(Progress {
        memory_id: id,
        stage: "hooks",
        fraction: 1.0,
        message: "Done".into(),
    });
    Ok(m)
}

/// Run hook scripts of `event` for a memory (all of them, or `only` these):
/// merges what they answer and notes how each went, in the memory and in the
/// event log. The caller saves the memory when any ran. Never fails for a
/// hook's sake.
fn run_hooks(
    lib: &Library,
    index: &Index,
    cfg: &Config,
    event: &str,
    only: Option<&[PathBuf]>,
    dir: &Path,
    m: &mut Memory,
) -> Result<Vec<hooks::HookResult>> {
    if !cfg.hooks.enabled {
        return Ok(Vec::new());
    }
    let all;
    let scripts = match only {
        Some(scripts) => scripts,
        None => {
            all = hooks::scripts(lib, event);
            &all
        }
    };
    let timeout = Duration::from_secs(cfg.hooks.timeout_seconds);
    let results = hooks::run_scripts(lib, event, dir, m, timeout, scripts);
    for r in &results {
        let error = hooks::result_ok(r).err().map(|e| e.to_string());
        if let Some(e) = &error {
            tracing::warn!("hook: {e}");
        }
        index.emit(
            HOOK_RAN,
            Some(&m.id),
            BY_LAKE,
            json!({
                "hook": format!("{event}/{}", r.script),
                "ok": error.is_none(),
                "exit": r.exit,
                "seconds": r.seconds,
                "error": error,
            }),
        )?;
    }
    hooks::record(m, event, &results);
    hooks::apply(m, &results);
    Ok(results)
}

/// Write the memory's note to the notes folder, unless an `on-export` hook
/// holds it back (exit 2): `None` then, and nothing is written. Every way of
/// exporting goes through here, so a hook's "not this one" always holds.
pub fn export_unless_held(
    lib: &Library,
    index: &Index,
    cfg: &Config,
    dir: &Path,
    m: &mut Memory,
    t: Option<&Transcript>,
) -> Result<Option<crate::memory::ExportRecord>> {
    let results = run_hooks(lib, index, cfg, "on-export", None, dir, m)?;
    if hooks::vetoed(&results) {
        return Ok(None);
    }
    export_memory(dir, &cfg.export, m, t).map(Some)
}

/// Whether the memory's speaker labels are the work of the diarizer `id`
/// (true as well when it has none yet: nothing to redo).
pub fn labelled_by(dir: &Path, id: &str) -> bool {
    match Speakers::read(dir) {
        Ok(Some(sp)) => sp.engine == id,
        _ => true,
    }
}

/// Whether the memory's labels are the work of the router `id`.
pub fn sorted_by(m: &Memory, id: &str) -> bool {
    m.provenance.router.as_deref() == Some(id)
}

/// Title of a Droplet clip in which nothing was said.
pub const NO_SPEECH_TITLE: &str = "No speech";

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
        match export_unless_held(lib, index, &cfg, dir, m, t) {
            Ok(Some(_)) => {}
            Ok(None) => m.mark("export", "held", None),
            Err(e) => tracing::warn!("re-export: {e:#}"),
        }
    }
    Library::write_memory(dir, m)?;
    index.upsert(dir, m, t)?;
    Ok(())
}

/// Least clean speech (seconds) a "Me" found by the microphones must have
/// before it teaches the wearer's voice print.
const ENROL_MIN_S: f32 = 4.0;

#[allow(clippy::too_many_arguments)]
fn speakers_stage(
    lib: &Library,
    dir: &Path,
    m: &Memory,
    a: &Audio,
    pcm: &[f32],
    t: &mut Transcript,
    diarizer: &dyn speakers::Diarizer,
    on: OnProgress,
) -> Result<(Speakers, bool)> {
    let started = Instant::now();
    let id = m.id.clone();
    let mut report = |f: f32| {
        on(Progress {
            memory_id: id.clone(),
            stage: "speakers",
            fraction: f * 0.95,
            message: "Finding who spoke".into(),
        })
    };
    let d = diarizer.diarize(pcm, &mut report)?;
    // MIC1 (top) is left, MIC2 right; the raw channels, before any cleaning,
    // so the delay and level between them are the room's, not the merge's
    let cues = if m.source.is_droplet() && a.channels.len() == 2 {
        let top = lake_audio::resample::resample(&a.channels[0], a.sample_rate, 16_000);
        let bottom = lake_audio::resample::resample(&a.channels[1], a.sample_rate, 16_000);
        Some(speakers::wearer_cues(&top, &bottom, &d))
    } else {
        None
    };
    let _book = speakers::book_lock();
    let mut book = VoiceBook::load(&lib.root)?;
    // A run starts from what the other memories taught: whatever this memory
    // taught before is taken back first, so a second run neither counts its
    // voices twice nor recognises them by their own earlier prints.
    let taught_before = book.unlearn_memory(&m.id);
    // names the user gave before stay
    let previous = Speakers::read(dir).ok().flatten();
    let mut sp = speakers::label(&d, cues.as_deref(), &book, diarizer.id(), diarizer.model());
    if let Some(prev) = &previous {
        let known =
            |voice: &str| book.get(voice).is_some() || taught_before.iter().any(|v| v == voice);
        keep_user_names(&mut sp, prev, &known);
    }
    let mut learned = !taught_before.is_empty();
    for s in &sp.speakers {
        let Some(voice) = s.voice_id.as_deref() else {
            continue;
        };
        let from = speakers::taught_key(&m.id, &s.id);
        let teach = match s.source.as_str() {
            // The microphones are sure who the wearer is: that teaches the
            // wearer's voice print, so phone recordings and imports find
            // "Me" too.
            "wearer-mics" => s.talk_ms as f32 / 1000.0 >= ENROL_MIN_S,
            // a name the user gave teaches again what it taught before (not
            // a voice the user has since told Lake to forget)
            "user" => taught_before.iter().any(|v| v == voice),
            _ => false,
        };
        if teach {
            book.learn_from(Some(voice), &s.label, &from, &s.print, s.print_seconds());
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
    Ok((sp, learned))
}

/// For how long speaker `i` of `a` and speaker `j` of `b` talk at the same
/// time, in ms (two runs over one recording).
fn shared_ms(a: &Speakers, i: usize, b: &Speakers, j: usize) -> u64 {
    let mut ms = 0u64;
    for x in a.turns.iter().filter(|t| t.voice == i) {
        for y in b.turns.iter().filter(|t| t.voice == j) {
            let (start, end) = (x.start_ms.max(y.start_ms), x.end_ms.min(y.end_ms));
            ms += end.saturating_sub(start) as u64;
        }
    }
    ms
}

/// How alike a speaker's prints from two runs over the same audio must be
/// for a name given by hand to carry over. Two runs differ in which frames
/// each voice gets and, between Lake versions, in how the print is made
/// (0.85 for the mean-of-windows print against the whole-speech one on a
/// real clip); different people in one clip stay far below.
const SAME_SPEAKER_AGAIN: f32 = 0.6;

/// After a re-run, a speaker the user had named keeps its name when the new
/// voice is the same one (same voice print). A named speaker whose print was
/// removed with its person (`edit::forget_voice`) is found by when it talks:
/// the new speaker who talks through at least half of its turns. That one
/// gets its print back only if Lake knows the voice again (`known`: the
/// person was named once more since); a forgotten voice stays without one.
fn keep_user_names(sp: &mut Speakers, prev: &Speakers, known: &dyn Fn(&str) -> bool) {
    for (i, old) in prev.speakers.iter().enumerate() {
        if old.source != "user" {
            continue;
        }
        if old.print.is_empty() {
            let talk = shared_ms(prev, i, prev, i);
            let best = (0..sp.speakers.len())
                .filter(|j| sp.speakers[*j].source != "user")
                .map(|j| (shared_ms(prev, i, sp, j), j))
                .filter(|(ms, _)| *ms > 0 && *ms * 2 >= talk)
                .max_by_key(|(ms, _)| *ms);
            if let Some((_, j)) = best {
                let s = &mut sp.speakers[j];
                s.label = old.label.clone();
                s.voice_id = old.voice_id.clone();
                s.source = "user".into();
                if !old.voice_id.as_deref().is_some_and(known) {
                    s.print = Vec::new();
                    s.print_s = 0.0;
                }
            }
            continue;
        }
        let best = sp
            .speakers
            .iter_mut()
            .filter(|s| s.source != "user")
            .map(|s| (speakers::cosine(&s.print, &old.print), s))
            .filter(|(c, _)| *c >= SAME_SPEAKER_AGAIN)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, s)) = best {
            s.label = old.label.clone();
            s.voice_id = old.voice_id.clone();
            s.source = "user".into();
        }
    }
    // the unnamed count from 1 among themselves
    let mut n = 0;
    for s in sp.speakers.iter_mut() {
        if s.voice_id.is_none() {
            n += 1;
            s.label = format!("Speaker {n}");
        }
    }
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
