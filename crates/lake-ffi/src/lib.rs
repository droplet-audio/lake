//! lake-ffi: Lake's core behind two C functions that pass JSON, for a host
//! that is not Rust. The iOS app (`apps/ios`) is the host today: it brings
//! the speech recogniser (a callback), and everything else that happens to a
//! clip is the same code the desktop runs: the library on disk, the index,
//! the pipeline, the rules. Contract: `include/lake_ffi.h`, methods: docs/FFI.md.
pub mod store;

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use lake_core::engines::{Engines, Transcriber};
use lake_core::transcript::{Segment, Transcript};
use lake_core::{pipeline, Index, Library, Memory};
use lake_device::clips::{ClipInfo, FLAG_OPEN, FLAG_TIME_APPROX};
use lake_ml::HeuristicEnricher;
use serde::Deserialize;
use serde_json::{json, Value};

/// The host's recogniser: see `lake_transcribe_fn` in `lake_ffi.h`.
pub type TranscribeFn = unsafe extern "C" fn(*mut c_void, *const f32, usize) -> *mut c_char;

/// # Safety
/// `method` and `args_json` are NUL-terminated strings or null. `transcribe`,
/// if given, follows the contract in `lake_ffi.h`; `ctx` is whatever it wants.
#[no_mangle]
pub unsafe extern "C" fn lake_call(
    method: *const c_char,
    args_json: *const c_char,
    transcribe: Option<TranscribeFn>,
    ctx: *mut c_void,
) -> *mut c_char {
    let text = |p: *const c_char| {
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    };
    let (method, args) = (text(method), text(args_json));
    let host = transcribe.map(|f| Host { f, ctx });
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        call(&method, &args, host.as_ref())
    }))
    .unwrap_or_else(|_| json!({ "error": format!("{method}: Lake stopped unexpectedly") }));
    // serde_json escapes control characters, so there is no NUL inside
    CString::new(answer.to_string())
        .unwrap_or_else(|_| CString::new(r#"{"error":"unprintable answer"}"#).unwrap())
        .into_raw()
}

/// # Safety
/// `answer` came from `lake_call` and is released once.
#[no_mangle]
pub unsafe extern "C" fn lake_free(answer: *mut c_char) {
    if !answer.is_null() {
        drop(CString::from_raw(answer));
    }
}

/// The host's recogniser and what it wants passed back.
pub struct Host {
    pub f: TranscribeFn,
    pub ctx: *mut c_void,
}

/// One method, as `lake_call` runs it: `{"ok": ...}` or `{"error": "..."}`.
pub fn call(method: &str, args: &str, host: Option<&Host>) -> Value {
    let run = || -> Result<Value> {
        let args: Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).context("the arguments are not JSON")?
        };
        dispatch(method, args, host)
    };
    match run() {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "error": format!("{e:#}") }),
    }
}

fn dispatch(method: &str, args: Value, host: Option<&Host>) -> Result<Value> {
    match method {
        "library.open" => library_open(args),
        "clip.held" => clip_held(args),
        "clip.preview" => clip_preview(args, host),
        "clip.import" => clip_import(args, host),
        "audio.import" => audio_import(args, host),
        "memories.list" => memories_list(args),
        "memory.get" => memory_get(args),
        "memory.set_title" => memory_set_title(args),
        "memory.set_label" => memory_set_label(args),
        "memory.delete" => memory_delete(args),
        other => bail!("unknown method {other}"),
    }
}

fn parse<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T> {
    serde_json::from_value(args).context("arguments")
}

fn open(library: &Path) -> Result<(Library, Index)> {
    let lib = Library::open_or_create(library)?;
    let index = Index::open(&lib)?;
    Ok((lib, index))
}

// ---- the host's recogniser as a pipeline engine ----

struct HostTranscriber<'a> {
    host: &'a Host,
    engine: String,
    model: String,
    /// Time spent inside the host's callback, ms.
    spent_ms: Mutex<f64>,
}

// The pipeline wants its engines shareable between threads. The host's
// function is only ever called on the thread that called `lake_call`, before
// that call returns, which is what `lake_ffi.h` promises the host.
unsafe impl Send for HostTranscriber<'_> {}
unsafe impl Sync for HostTranscriber<'_> {}

#[derive(Deserialize)]
struct HostTranscript {
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    segments: Vec<Segment>,
}

impl Transcriber for HostTranscriber<'_> {
    fn id(&self) -> &str {
        &self.engine
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn transcribe(
        &self,
        pcm: &[f32],
        _language: Option<&str>,
        progress: &mut dyn FnMut(f32),
    ) -> Result<Transcript> {
        let started = Instant::now();
        // SAFETY: the contract of `lake_transcribe_fn`
        let raw = unsafe { (self.host.f)(self.host.ctx, pcm.as_ptr(), pcm.len()) };
        *self.spent_ms.lock().unwrap() += started.elapsed().as_secs_f64() * 1000.0;
        if raw.is_null() {
            bail!("the speech recogniser gave no answer");
        }
        // SAFETY: a NUL-terminated string from malloc, ours to free
        let text = unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned();
        unsafe { libc::free(raw.cast()) };
        let answer: HostTranscript =
            serde_json::from_str(&text).context("the speech recogniser's answer is not JSON")?;
        progress(1.0);
        let mut t = Transcript::new(&self.engine, &self.model);
        t.language = answer.language;
        t.segments = answer
            .segments
            .into_iter()
            .filter(|s| !s.text.trim().is_empty())
            .collect();
        Ok(t)
    }
}

#[derive(Deserialize)]
struct EngineArgs {
    /// What the host's recogniser is called in `memory.json`.
    #[serde(default = "default_engine")]
    engine: String,
    #[serde(default = "default_model")]
    model: String,
}

fn default_engine() -> String {
    "host".into()
}

fn default_model() -> String {
    "unknown".into()
}

/// What a run through the pipeline took, for the app's Timings screen.
#[derive(Default)]
struct Clock {
    /// (stage, when it began), in order.
    began: Vec<(&'static str, Instant)>,
}

impl Clock {
    fn on(&mut self, p: &pipeline::Progress) {
        if self.began.last().map(|(s, _)| *s) != Some(p.stage) {
            self.began.push((p.stage, Instant::now()));
        }
    }

    /// ms per stage; the last one ends now.
    fn stages(&self) -> BTreeMap<&'static str, f64> {
        let end = Instant::now();
        let mut out = BTreeMap::new();
        for (i, (stage, at)) in self.began.iter().enumerate() {
            let until = self.began.get(i + 1).map_or(end, |(_, t)| *t);
            *out.entry(*stage).or_insert(0.0) += until.duration_since(*at).as_secs_f64() * 1000.0;
        }
        out
    }
}

struct Imported {
    memory: Memory,
    dir: PathBuf,
    duplicate: bool,
    timings: Value,
}

/// A file through Lake's own import: ingest, then every stage the phone has
/// an engine for. Labels come from the rules; the router's stage stays
/// pending, as on a computer whose router model is not installed.
fn import(
    lib: &Library,
    index: &Index,
    path: &Path,
    host: Option<&Host>,
    names: EngineArgs,
) -> Result<Imported> {
    let host = host.ok_or_else(|| anyhow!("this method needs the host's speech recogniser"))?;
    let transcriber = HostTranscriber {
        host,
        engine: names.engine,
        model: names.model,
        spent_ms: Mutex::new(0.0),
    };
    let enricher = HeuristicEnricher::new();
    let mut engines = Engines {
        transcriber: &transcriber,
        router: None,
        enricher: &enricher,
        diarizer: None,
    };
    let started = Instant::now();
    let mut clock = Clock::default();
    let mut on = |p: pipeline::Progress| clock.on(&p);
    let ingested = pipeline::ingest(lib, index, path, &mut on)?;
    let memory = pipeline::process(lib, index, &mut engines, &ingested.dir, &mut on)?;
    let recogniser_ms = *transcriber.spent_ms.lock().unwrap();
    let timings = json!({
        "total_ms": started.elapsed().as_secs_f64() * 1000.0,
        // inside the host's recogniser; the rest of "transcribe" is Lake's
        // audio cleanup before it
        "recogniser_ms": recogniser_ms,
        "stages_ms": clock.stages(),
    });
    Ok(Imported {
        memory,
        dir: ingested.dir,
        duplicate: ingested.duplicate,
        timings,
    })
}

/// What a list row and a notification need of a memory.
fn brief(m: &Memory, dir: &Path) -> Result<Value> {
    let text = Library::read_transcript(dir)?
        .map(|t| t.text())
        .unwrap_or_default();
    Ok(json!({
        "id": m.id,
        "title": m.title,
        "labels": m.labels,
        "tags": m.tags,
        "when": m.when(),
        "start_estimated": m.start_estimated,
        "duration_ms": m.duration_ms,
        "status": m.status(),
        "source": if m.source.is_droplet() { "droplet" } else { "file" },
        "text": text,
    }))
}

// ---- methods ----

#[derive(Deserialize)]
struct LibraryArgs {
    library: PathBuf,
}

fn library_open(args: Value) -> Result<Value> {
    let a: LibraryArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    // the files are the truth: a library copied in from elsewhere, or an
    // index lost with the app's caches, is read again
    if index.count()? != lib.memory_dirs().len() {
        index.rebuild(&lib)?;
    }
    Ok(json!({
        "library": lib.root,
        "lake_version": lake_core::LAKE_VERSION,
        "memories": index.count()?,
    }))
}

#[derive(Deserialize)]
struct ClipArgs {
    id: u32,
    start: u32,
    #[serde(default)]
    duration_ms: u32,
    bytes: u32,
    #[serde(default)]
    flags: u8,
}

impl ClipArgs {
    fn info(&self) -> ClipInfo {
        ClipInfo {
            id: self.id,
            start: self.start,
            duration_ms: self.duration_ms,
            bytes: self.bytes,
            flags: self.flags,
            open: self.flags & FLAG_OPEN != 0,
            time_approx: self.flags & FLAG_TIME_APPROX != 0,
        }
    }
}

#[derive(Deserialize)]
struct Boot {
    boot_id: u32,
    boot_ms: u64,
}

#[derive(Deserialize)]
struct HeldClip {
    #[serde(flatten)]
    clip: ClipArgs,
    /// The clip's stamp, read from its first bytes.
    #[serde(default)]
    stamp: Option<Boot>,
}

#[derive(Deserialize)]
struct HeldArgs {
    library: PathBuf,
    #[serde(default)]
    serial: Option<String>,
    clips: Vec<HeldClip>,
}

/// Which of the Droplet's clips this library already holds, in the order
/// asked. A clip being recorded is never held.
fn clip_held(args: Value) -> Result<Value> {
    let a: HeldArgs = parse(args)?;
    let lib = Library::open_or_create(&a.library)?;
    let ledger = store::ledger(&store::clip_dir(&lib.root, a.serial.as_deref()));
    let held: Vec<bool> = a
        .clips
        .iter()
        .map(|c| {
            let key = store::ledger_key(
                c.clip.start,
                c.clip.id,
                c.clip.bytes,
                c.stamp.as_ref().map(|s| (s.boot_id, s.boot_ms)),
            );
            c.clip.flags & FLAG_OPEN == 0 && ledger.contains(&key)
        })
        .collect();
    Ok(json!(held))
}

#[derive(Deserialize)]
struct PreviewArgs {
    library: PathBuf,
    /// A folder Lake may empty and fill: the preview's working library.
    scratch: PathBuf,
    /// One microphone of the clip as READ_CHANNEL sent it.
    path: PathBuf,
    clip: ClipArgs,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    device: Option<Boot>,
    now_unix: u32,
    #[serde(flatten)]
    names: EngineArgs,
}

/// What Lake makes of a clip from one of its microphones alone: the words,
/// the title and the labels the rules give it. Nothing is added to the
/// library; the whole clip follows through `clip.import`.
///
/// It is a real import into a working library that has the person's rules
/// and settings, so what is shown first is decided by the code that decides
/// the final memory.
fn clip_preview(args: Value, host: Option<&Host>) -> Result<Value> {
    let a: PreviewArgs = parse(args)?;
    let lib = Library::open_or_create(&a.library)?;
    let stream = std::fs::read(&a.path).with_context(|| a.path.display().to_string())?;
    let audio = lake_device::split_channel(&stream);
    if audio.packets.is_empty() {
        bail!("no audio in what arrived of the clip");
    }
    if a.scratch.starts_with(&lib.root) || lib.root.starts_with(&a.scratch) {
        bail!("the working folder must be outside the library");
    }
    let _ = std::fs::remove_dir_all(&a.scratch);
    let scratch = Library::open_or_create(&a.scratch)?;
    std::fs::copy(lib.config_path(), scratch.config_path())?;
    copy_dir(&lib.rules_dir(), &scratch.rules_dir())?;
    let index = Index::open(&scratch)?;

    let c = a.clip.info();
    let boot = a.device.as_ref().map(|d| (d.boot_id, d.boot_ms));
    let (start, estimated) = store::clip_start(&c, audio.meta.as_ref(), boot, a.now_unix);
    let name = store::clip_name(start, estimated, c.id);
    let pcm = lake_audio::droplet::decode_packets(&audio.packets)?;
    let pcm = lake_audio::droplet::gain_limited(&[pcm], lake_audio::droplet::GAIN_DB);
    let flac = a.scratch.join(format!("{name}.flac"));
    lake_audio::droplet::write_flac(&flac, lake_audio::droplet::RATE, &pcm)?;
    let note = lake_core::clip_note::ClipNote {
        serial: a.serial.clone(),
        clip_id: c.id,
        start_unix: start,
        start_estimated: estimated,
        duration_ms: (audio.packets.len() as u32).saturating_mul(20),
        press_ms: audio.meta.as_ref().and_then(|m| m.press_ms),
        boot_id: audio.meta.as_ref().map(|m| m.boot_id),
        boot_ms: audio.meta.as_ref().map(|m| m.boot_ms),
        raw: String::new(),
        raw_sha256: String::new(),
    };
    std::fs::write(
        lake_core::clip_note::ClipNote::path_for(&flac),
        serde_json::to_vec(&note)?,
    )?;
    let done = import(&scratch, &index, &flac, host, a.names)?;
    let mut out = brief(&done.memory, &done.dir)?;
    out["timings"] = done.timings;
    drop(index);
    let _ = std::fs::remove_dir_all(&a.scratch);
    Ok(out)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok(()); // no rules of the person's own
    };
    std::fs::create_dir_all(to)?;
    for e in entries.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct ImportClipArgs {
    library: PathBuf,
    /// The whole clip as the Droplet sent it.
    path: PathBuf,
    clip: ClipArgs,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    device: Option<Boot>,
    now_unix: u32,
    #[serde(flatten)]
    names: EngineArgs,
}

/// Keeps a whole clip (`store`) and makes it a memory.
fn clip_import(args: Value, host: Option<&Host>) -> Result<Value> {
    let a: ImportClipArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    let data = std::fs::read(&a.path).with_context(|| a.path.display().to_string())?;
    let started = Instant::now();
    let stored = store::store_clip(
        &lib.root,
        a.serial.as_deref(),
        &a.clip.info(),
        a.device.as_ref().map(|d| (d.boot_id, d.boot_ms)),
        a.now_unix,
        &data,
    )?;
    let store_ms = started.elapsed().as_secs_f64() * 1000.0;
    let done = import(&lib, &index, &stored.flac, host, a.names)?;
    let mut timings = done.timings;
    timings["store_ms"] = json!(store_ms);
    Ok(json!({
        "memory": brief(&done.memory, &done.dir)?,
        "duplicate": done.duplicate,
        "whole": stored.whole,
        "flac": stored.flac,
        "raw": stored.raw,
        "raw_sha256": stored.raw_sha256,
        "timings": timings,
    }))
}

#[derive(Deserialize)]
struct ImportAudioArgs {
    library: PathBuf,
    path: PathBuf,
    #[serde(flatten)]
    names: EngineArgs,
}

/// Any audio file Lake reads, made a memory (`lake import` on a computer).
fn audio_import(args: Value, host: Option<&Host>) -> Result<Value> {
    let a: ImportAudioArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    let done = import(&lib, &index, &a.path, host, a.names)?;
    Ok(json!({
        "memory": brief(&done.memory, &done.dir)?,
        "duplicate": done.duplicate,
        "timings": done.timings,
    }))
}

#[derive(Deserialize)]
struct ListArgs {
    library: PathBuf,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    200
}

/// Newest first.
fn memories_list(args: Value) -> Result<Value> {
    let a: ListArgs = parse(args)?;
    let (_lib, index) = open(&a.library)?;
    let mut out = Vec::new();
    for s in index.list(a.limit)? {
        let dir = PathBuf::from(&s.dir);
        let Ok(m) = Library::read_memory(&dir) else {
            continue; // in the index, gone from the disk
        };
        out.push(brief(&m, &dir)?);
    }
    Ok(json!(out))
}

#[derive(Deserialize)]
struct MemoryArgs {
    library: PathBuf,
    id: String,
}

fn locate(lib: &Library, index: &Index, id: &str) -> Result<PathBuf> {
    index
        .dir_of(id)?
        .map(PathBuf::from)
        .filter(|d| d.exists())
        .or_else(|| lib.find_dir(id))
        .ok_or_else(|| anyhow!("memory {id} not found"))
}

/// One memory in full: `memory.json`, the transcript, where its audio is and
/// its waveform.
fn memory_get(args: Value) -> Result<Value> {
    let a: MemoryArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    let dir = locate(&lib, &index, &a.id)?;
    let m = Library::read_memory(&dir)?;
    let peaks: Value = std::fs::read(dir.join(lake_core::library::PEAKS_JSON))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    Ok(json!({
        "brief": brief(&m, &dir)?,
        "audio": Library::source_file(&dir, &m),
        "transcript": Library::read_transcript(&dir)?,
        "peaks": peaks,
        "memory": m,
    }))
}

#[derive(Deserialize)]
struct TitleArgs {
    library: PathBuf,
    id: String,
    title: String,
}

fn memory_set_title(args: Value) -> Result<Value> {
    let a: TitleArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    let m = lake_core::edit::set_title(&lib, &index, &a.id, &a.title)?;
    brief(&m, &locate(&lib, &index, &a.id)?)
}

#[derive(Deserialize)]
struct LabelArgs {
    library: PathBuf,
    id: String,
    label: String,
    /// true: on, false: off, null: as Lake decides.
    #[serde(default)]
    on: Option<bool>,
}

fn memory_set_label(args: Value) -> Result<Value> {
    let a: LabelArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    let m = lake_core::edit::set_label(&lib, &index, None, &a.id, &a.label, a.on)?;
    brief(&m, &locate(&lib, &index, &a.id)?)
}

fn memory_delete(args: Value) -> Result<Value> {
    let a: MemoryArgs = parse(args)?;
    let (lib, index) = open(&a.library)?;
    lake_core::edit::delete(&lib, &index, &a.id)?;
    Ok(Value::Null)
}
