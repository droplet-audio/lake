//! Lake desktop: a thin Tauri layer over lake-core. One worker thread runs
//! the pipeline; the UI gets events, never blocks.
mod clip_sync;
mod device;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use lake_core::config::Config;
use lake_core::engines::{Embedder, Router};
use lake_core::engines::{Engines, Transcriber};
use lake_core::index::{MemorySummary, SearchHit};
use lake_core::library::{Library, MEMORY_MD, PEAKS_JSON};
use lake_core::memory::Memory;
use lake_core::transcript::Transcript;
use lake_core::Index;
use lake_ml::{E5Router, ModelManager, TitlingEnricher};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

mod login_item;
#[cfg(target_os = "linux")]
mod media_server;
mod presence;
mod updates;
use updates::Updates;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Status {
    Ready,
    Working {
        queued: usize,
        memory_id: Option<String>,
        stage: String,
        fraction: f32,
        message: String,
    },
    Attention {
        message: String,
        action: Option<String>,
    },
}

enum Job {
    Import(PathBuf),
    /// A file Lake made itself (a recording); removed after a good import.
    ImportOwned(PathBuf),
    /// A Droplet clip Lake copied on its own (a sync, a copy left from the
    /// last run). Imported like any file, but if it is in the library
    /// already nothing is said: the person did not ask for this import.
    ImportClip(PathBuf),
    Resume(PathBuf),
    /// Sort an older memory that was transcribed before the router's model
    /// was installed. Needs no speech model.
    Route(PathBuf),
    /// Try again to load the engines and run the jobs kept back.
    Retry,
    /// Label the speakers of every memory transcribed before the speaker
    /// models were there.
    Backfill,
}

/// The router, loaded once its model is installed, shared by the worker (to
/// sort memories) and the label command (to learn from corrections).
/// The sorting model, loaded on first use and let go after `ROUTER_IDLE` without
/// use (it holds about 1.1 GB of RAM; loading it again takes 1 to 2 s).
type RouterSlot = Arc<Mutex<RouterCell>>;

#[derive(Default)]
struct RouterCell {
    router: Option<Arc<E5Router>>,
    used: Option<std::time::Instant>,
}

const ROUTER_IDLE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Unloads the router once it has been idle for `ROUTER_IDLE` and nobody holds
/// it. Corrections are saved as they are made, so nothing is lost.
fn router_idler(slot: RouterSlot) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let mut c = slot.lock().unwrap();
        let idle = c.used.is_some_and(|t| t.elapsed() >= ROUTER_IDLE);
        let free = c.router.as_ref().is_some_and(|r| Arc::strong_count(r) == 1);
        if idle && free {
            c.router = None;
            tracing::info!(
                "router unloaded after {} min idle",
                ROUTER_IDLE.as_secs() / 60
            );
        }
    }
}

/// Whether the sorting model is downloaded (without loading it).
fn router_installed(lib: &Library) -> bool {
    let Ok(cfg) = lib.config() else { return false };
    ModelManager::new(lib.models_dir()).is_ok_and(|mm| mm.installed(&cfg.models.router))
}

/// The router if its model is installed, loading it the first time.
fn router_of(lib: &Library, slot: &RouterSlot) -> Option<Arc<E5Router>> {
    let mut c = slot.lock().unwrap();
    c.used = Some(std::time::Instant::now());
    if c.router.is_none() {
        let cfg = lib.config().ok()?;
        let mm = ModelManager::new(lib.models_dir()).ok()?;
        if !mm.installed(&cfg.models.router) {
            return None;
        }
        let started = std::time::Instant::now();
        match E5Router::open(&mm.path(&cfg.models.router), &lib.learned_dir()) {
            Ok(r) => {
                tracing::info!("router loaded in {:.1} s", started.elapsed().as_secs_f32());
                c.router = Some(Arc::new(r));
            }
            Err(e) => {
                tracing::warn!("router: {e:#}");
                return None;
            }
        }
    }
    c.router.clone()
}

/// Memories transcribed but not yet sorted by this Lake's router: made before
/// the router's model was there, or sorted by an older router.
fn unsorted(lib: &Library) -> Vec<PathBuf> {
    lib.memory_dirs()
        .into_iter()
        .filter(|d| {
            Library::read_memory(d)
                .map(|m| {
                    m.stage_done("transcribe")
                        && (!m.stage_done("route")
                            || !lake_core::pipeline::sorted_by(&m, lake_ml::router::ROUTER_ID))
                })
                .unwrap_or(false)
        })
        .collect()
}

/// Stands in for the speech model on jobs that only sort: those memories are
/// transcribed already, so it is never called.
struct NoTranscriber;
impl Transcriber for NoTranscriber {
    fn id(&self) -> &str {
        "none"
    }
    fn model(&self) -> &str {
        "none"
    }
    fn transcribe(
        &self,
        _pcm: &[f32],
        _language: Option<&str>,
        _progress: &mut dyn FnMut(f32),
    ) -> anyhow::Result<Transcript> {
        anyhow::bail!("no speech model loaded")
    }
}

pub struct AppState {
    lib: Library,
    /// The last search and whether it was answered without the meaning model,
    /// for the line the history keeps of it.
    last_search: Mutex<Option<(String, bool)>>,
    /// Counts searches, so one that a newer one has overtaken can stop early.
    searches: std::sync::atomic::AtomicU64,
    index: Mutex<Index>,
    jobs: Sender<Job>,
    queued: Arc<Mutex<usize>>,
    status: Arc<Mutex<Status>>,
    recording: Arc<Mutex<RecSlot>>,
    /// The microphone looked up ahead of time, so a click only has to open it.
    primed: Arc<Mutex<Option<lake_audio::capture::PreparedInput>>>,
    /// Models being downloaded: a second request for one joins the running
    /// download (its progress events) instead of starting another.
    pulling: Arc<Mutex<std::collections::HashSet<String>>>,
    /// Files queued for import and memories queued for a resume: asking again
    /// while one is waiting or running does nothing (a double drop, a double
    /// click on Retry).
    inflight: Inflight,
    router: RouterSlot,
    /// The recording the player plays in a protected library, as WAV: held
    /// here and nowhere on the disk, one at a time.
    playing: Mutex<Option<(String, Arc<Vec<u8>>)>>,
}

type Inflight = Arc<Mutex<std::collections::HashSet<PathBuf>>>;

fn job_key(job: &Job) -> Option<&PathBuf> {
    match job {
        Job::Import(p)
        | Job::ImportOwned(p)
        | Job::ImportClip(p)
        | Job::Resume(p)
        | Job::Route(p) => Some(p),
        Job::Retry | Job::Backfill => None,
    }
}

/// Look the default input up on a thread and keep it ready. Cheap, silent
/// (no capture, no indicator); called at start-up, on hover, after a take.
fn prime_input(primed: &Arc<Mutex<Option<lake_audio::capture::PreparedInput>>>) {
    let primed = primed.clone();
    std::thread::spawn(move || {
        let fresh = lake_audio::capture::PreparedInput::open(None).ok();
        *primed.lock().unwrap() = fresh;
    });
}

struct ActiveRecording {
    recorder: lake_audio::capture::Recorder,
    started_at: String,
}

/// The one recording the app can hold. Opening the microphone takes a
/// moment, so there is a `Starting` step the UI can show at once.
enum RecSlot {
    Idle,
    Starting,
    Live(ActiveRecording),
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum RecordingStatus {
    Idle,
    Starting,
    Recording {
        started_at: String,
        elapsed_ms: u64,
        /// Loudest RMS level since the last status, 0..1.
        level: f32,
        device: String,
    },
    Failed {
        message: String,
    },
}

/// How often the UI hears about the clock and the level while recording.
const RECORDING_TICK: std::time::Duration = std::time::Duration::from_millis(100);

#[derive(Debug, Clone, Serialize)]
pub struct RecordingResult {
    duration_ms: u64,
    /// False when the recording was too short to keep.
    imported: bool,
}

/// Recordings shorter than this are discarded on stop (an accidental click).
const MIN_RECORDING_MS: u64 = 500;

fn recording_status(rec: &RecSlot) -> RecordingStatus {
    match rec {
        RecSlot::Live(r) => RecordingStatus::Recording {
            started_at: r.started_at.clone(),
            elapsed_ms: r.recorder.elapsed_ms(),
            level: r.recorder.take_peak(),
            device: r.recorder.device().to_string(),
        },
        RecSlot::Starting => RecordingStatus::Starting,
        RecSlot::Idle => RecordingStatus::Idle,
    }
}

/// Where a recording is written until it is imported: `<library>/inbox`.
pub fn recording_path(lib: &Library) -> PathBuf {
    let now = jiff::Zoned::now();
    lib.root.join("inbox").join(format!(
        "Recording {}.wav",
        now.strftime("%Y-%m-%d %H.%M.%S")
    ))
}

#[derive(Serialize)]
pub struct LibraryInfo {
    path: String,
    count: usize,
    /// Every label with its count, in display order.
    labels: Vec<LabelCount>,
    config: Config,
    status: Status,
    version: String,
}

#[derive(Serialize)]
pub struct LabelCount {
    id: String,
    name: String,
    description: String,
    count: usize,
    /// Which of the app's own-label colours it wears; 0 for the router's labels.
    color: u8,
    /// Made by the person, so it can be removed.
    own: bool,
}

/// Most disk the player's WAV copies may take (about three hours of
/// 16 kHz stereo); the oldest go first.
const PLAYBACK_CACHE_BYTES: u64 = 1 << 30;

/// The scheme the window plays a protected library's recordings through:
/// `lake-audio://localhost/<memory id>` (docs/UI-API.md).
const AUDIO_SCHEME: &str = "lake-audio";

/// What the window is given in place of a file for a memory's audio in a
/// protected library: `memory:<id>`, which it plays through [`AUDIO_SCHEME`].
const FROM_MEMORY: &str = "memory:";

/// The most bytes one answer of the audio protocol carries, as in Tauri's
/// own asset protocol: the player asks for the next part.
const AUDIO_PART: u64 = 1000 * 1024;

/// A memory's audio as the window is given it: the file, or for a protected
/// library `memory:<id>`. A recording is a locked file there, and a copy
/// the player could open would be a plain one, so it is played from Lake's
/// memory. `None` when the memory has no audio.
fn audio_for_window(lib: &Library, dir: &Path, memory: &Memory) -> Option<String> {
    let source = Library::source_file(dir, memory)?;
    Some(if lib.is_protected() {
        format!("{FROM_MEMORY}{}", memory.id)
    } else {
        source.to_string_lossy().into_owned()
    })
}

/// A recording as the WAV the player plays, read through the library's door
/// (a locked file is unlocked into memory): a WAV file as it is, any other
/// as the 16-bit WAV the player's copy is in a plain library.
fn wav_of(source: &Path) -> anyhow::Result<Vec<u8>> {
    if lake_audio::playback::needs_copy(source) {
        lake_audio::playback::wav_bytes(&lake_core::library::decode(source)?)
    } else {
        Ok(lake_core::library::read(source)?)
    }
}

/// The audio of the memory `id` for the player, in memory. The one held is
/// let go when another is asked for; a second request for the same one
/// (the player asks in parts) waits for the first and shares its bytes.
fn playing(state: &AppState, id: &str) -> anyhow::Result<Arc<Vec<u8>>> {
    let mut slot = state.playing.lock().unwrap();
    if let Some((held, wav)) = slot.as_ref() {
        if held == id {
            return Ok(wav.clone());
        }
    }
    *slot = None;
    anyhow::ensure!(
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()),
        "not the id of a memory"
    );
    let dir = locate(state, id).map_err(anyhow::Error::msg)?;
    let memory = Library::read_memory(&dir)?;
    let source = Library::source_file(&dir, &memory)
        .ok_or_else(|| anyhow::anyhow!("memory {id} has no audio"))?;
    let wav = Arc::new(wav_of(&source)?);
    *slot = Some((id.to_string(), wav.clone()));
    Ok(wav)
}

/// The first range of a `Range` header (`bytes=a-b`, `bytes=a-`,
/// `bytes=-n`) as first and last byte within `len` bytes. `None` when it
/// asks for none of them, or is not such a header.
fn byte_range(header: &str, len: u64) -> Option<(u64, u64)> {
    let last = len.checked_sub(1)?;
    let spec = header.trim().strip_prefix("bytes=")?.split(',').next()?;
    let (from, to) = spec.trim().split_once('-')?;
    let (start, end) = match (from.trim(), to.trim()) {
        ("", n) => (
            len.saturating_sub(n.parse::<u64>().ok().filter(|n| *n > 0)?),
            last,
        ),
        (from, "") => (from.parse().ok()?, last),
        (from, to) => (from.parse().ok()?, to.parse::<u64>().ok()?.min(last)),
    };
    (start <= end).then_some((start, end))
}

/// One answer of the audio protocol: all of `wav`, or the part a `Range`
/// header asks for, at most [`AUDIO_PART`] bytes of it.
fn audio_response(wav: &[u8], range: Option<&str>) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{header, Response, StatusCode};
    let len = wav.len() as u64;
    let answer = Response::builder()
        .header(header::CONTENT_TYPE, "audio/wav")
        .header(header::ACCEPT_RANGES, "bytes");
    let Some(range) = range else {
        return answer
            .header(header::CONTENT_LENGTH, len)
            .body(wav.to_vec())
            .expect("a response");
    };
    let Some((start, end)) = byte_range(range, len) else {
        return answer
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{len}"))
            .body(Vec::new())
            .expect("a response");
    };
    let end = end.min(start + AUDIO_PART - 1);
    answer
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
        .header(header::CONTENT_LENGTH, end + 1 - start)
        .body(wav[start as usize..=end as usize].to_vec())
        .expect("a response")
}

/// The audio of the memory `id` for the Linux player, which the media
/// server sends. As `answer_audio`: of an unlocked protected library only.
#[cfg(target_os = "linux")]
fn held_audio(app: &AppHandle, id: &str) -> Option<Arc<Vec<u8>>> {
    let state = app.try_state::<AppState>()?;
    if !state.lib.is_protected() {
        return None;
    }
    playing(&state, id)
        .inspect_err(|e| tracing::warn!("audio of {id}: {e:#}"))
        .ok()
}

/// Answers the window's request for a memory's audio. Only an unlocked
/// protected library is played this way; a plain one plays its files.
fn answer_audio(
    app: &AppHandle,
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{Response, StatusCode};
    let refuse = |status: StatusCode| {
        Response::builder()
            .status(status)
            .body(Vec::new())
            .expect("a response")
    };
    let Some(state) = app.try_state::<AppState>() else {
        return refuse(StatusCode::FORBIDDEN);
    };
    if !state.lib.is_protected() {
        return refuse(StatusCode::NOT_FOUND);
    }
    let id = request.uri().path().trim_start_matches('/');
    let range = request
        .headers()
        .get(tauri::http::header::RANGE)
        .and_then(|r| r.to_str().ok());
    match playing(&state, id) {
        Ok(wav) => audio_response(&wav, range),
        Err(e) => {
            tracing::warn!("audio of {id}: {e:#}");
            refuse(StatusCode::NOT_FOUND)
        }
    }
}

/// The file the player plays for a memory: its audio when that is WAV,
/// otherwise a WAV copy in Lake's cache folder, where every time is at an
/// exact byte (see `lake_audio::playback`). Decoding a long recording takes
/// seconds, so this runs off the main thread.
#[tauri::command]
async fn playback_audio(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<Option<String>> {
    let dir = locate(&state, &id)?;
    let memory = Library::read_memory(&dir).map_err(err)?;
    let Some(source) = Library::source_file(&dir, &memory) else {
        return Ok(None);
    };
    if state.lib.is_protected() {
        // no copy on the disk: the window plays it from Lake's memory
        return Ok(audio_for_window(&state.lib, &dir, &memory));
    }
    let cache = app.path().app_cache_dir().map_err(err)?.join("playback");
    // the copies are recordings: as closed to other accounts as the library
    lake_core::library::create_private(&cache).map_err(err)?;
    tauri::async_runtime::spawn_blocking(move || {
        lake_audio::playback::playable(&source, &memory.id, &cache, PLAYBACK_CACHE_BYTES)
            .map(|p| Some(p.to_string_lossy().into_owned()))
            .map_err(err)
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct MemoryDetail {
    memory: Memory,
    transcript: Option<Transcript>,
    speakers: Vec<SpeakerView>,
    peaks: Option<serde_json::Value>,
    audio_path: Option<String>,
    note: String,
    dir: String,
}

/// A speaker as the UI needs it (no voice print).
#[derive(Serialize)]
pub struct SpeakerView {
    id: String,
    label: String,
    me: bool,
    /// The remembered person this speaker is, if any.
    voice_id: Option<String>,
    /// "wearer-mics", "voice", "user" or "" (a new voice).
    source: String,
    confidence: Option<f32>,
    talk_ms: u64,
}

#[derive(Serialize)]
pub struct VoiceView {
    id: String,
    name: String,
    me: bool,
    samples: u32,
}

fn speaker_views(dir: &Path) -> Vec<SpeakerView> {
    lake_core::speakers::Speakers::read(dir)
        .ok()
        .flatten()
        .map(|sp| {
            sp.speakers
                .into_iter()
                .map(|s| SpeakerView {
                    me: s.voice_id.as_deref() == Some(lake_core::speakers::ME),
                    voice_id: s.voice_id,
                    id: s.id,
                    label: s.label,
                    source: s.source,
                    confidence: s.confidence,
                    talk_ms: s.talk_ms,
                })
                .collect()
        })
        .unwrap_or_default()
}

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    format!("{e:#}")
}

fn set_status(app: &AppHandle, st: &Arc<Mutex<Status>>, s: Status) {
    *st.lock().unwrap() = s.clone();
    let _ = app.emit("lake://status", &s);
}

#[tauri::command]
fn library_info(state: State<AppState>) -> CmdResult<LibraryInfo> {
    let index = state.index.lock().unwrap();
    let cfg = state.lib.config().map_err(err)?;
    let counts = index.label_counts().map_err(err)?;
    let labels: Vec<LabelCount> = lake_core::labels::all(&cfg.labels)
        .into_iter()
        .map(|l| LabelCount {
            count: counts
                .iter()
                .find(|(id, _)| *id == l.id)
                .map(|(_, n)| *n)
                .unwrap_or(0),
            id: l.id,
            name: l.name,
            description: l.description,
            color: l.color,
            own: l.own,
        })
        .collect();
    Ok(LibraryInfo {
        path: state.lib.root.to_string_lossy().into_owned(),
        count: index.count().map_err(err)?,
        labels,
        config: cfg,
        status: state.status.lock().unwrap().clone(),
        version: lake_core::LAKE_VERSION.into(),
    })
}

#[tauri::command]
fn list_memories(state: State<AppState>, limit: Option<usize>) -> CmdResult<Vec<MemorySummary>> {
    state
        .index
        .lock()
        .unwrap()
        .list(limit.unwrap_or(500))
        .map_err(err)
}

fn locate(state: &AppState, id: &str) -> CmdResult<PathBuf> {
    let from_index = state.index.lock().unwrap().dir_of(id).map_err(err)?;
    if let Some(d) = from_index {
        let p = PathBuf::from(d);
        if p.join(lake_core::library::MEMORY_JSON).exists() {
            // Older indexes may hold paths relative to a working directory;
            // the asset protocol needs an absolute one.
            return lake_core::library::absolute_path(&p).map_err(err);
        }
    }
    state
        .lib
        .find_dir(id)
        .ok_or_else(|| format!("memory {id} not found"))
}

#[tauri::command]
fn get_memory(state: State<AppState>, id: String) -> CmdResult<MemoryDetail> {
    let dir = locate(&state, &id)?;
    let memory = Library::read_memory(&dir).map_err(err)?;
    let transcript = Library::read_transcript(&dir).map_err(err)?;
    let peaks = lake_core::library::read_to_string(&dir.join(PEAKS_JSON))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let audio_path = audio_for_window(&state.lib, &dir, &memory);
    let note = lake_core::library::read_to_string(&dir.join(MEMORY_MD)).unwrap_or_default();
    Ok(MemoryDetail {
        memory,
        transcript,
        speakers: speaker_views(&dir),
        peaks,
        audio_path,
        note,
        dir: dir.to_string_lossy().into_owned(),
    })
}

/// Hands files to the import worker and shows them as queued.
fn queue_imports(
    app: &AppHandle,
    jobs: &Sender<Job>,
    queued: &Arc<Mutex<usize>>,
    status: &Arc<Mutex<Status>>,
    files: Vec<PathBuf>,
    job: fn(PathBuf) -> Job,
) -> Result<(), std::sync::mpsc::SendError<Job>> {
    let n = files.len();
    if n == 0 {
        return Ok(());
    }
    *queued.lock().unwrap() += n;
    let q = *queued.lock().unwrap();
    set_status(
        app,
        status,
        Status::Working {
            queued: q,
            memory_id: None,
            stage: "queued".into(),
            fraction: 0.0,
            message: format!("{q} to import"),
        },
    );
    for f in files {
        jobs.send(job(f))?;
    }
    Ok(())
}

#[tauri::command]
fn import_paths(app: AppHandle, state: State<AppState>, paths: Vec<String>) -> CmdResult<usize> {
    let mut files = Vec::new();
    for p in paths {
        let p = PathBuf::from(p);
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                let mut v: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|e| e.is_file() && lake_audio::decode::is_importable(e))
                    .collect();
                v.sort();
                files.extend(v);
            }
        } else if p.is_file() {
            files.push(p);
        }
    }
    // What the caller hears is how many audio files it handed over. One that
    // is queued already (a second drop of the same file) counts: it was
    // found, it is just not queued twice.
    let n = files.len();
    {
        // the same file twice in one drop, or again while it is still queued
        let mut inflight = state.inflight.lock().unwrap();
        files.retain(|f| inflight.insert(std::fs::canonicalize(f).unwrap_or_else(|_| f.clone())));
    }
    let files: Vec<PathBuf> = files
        .into_iter()
        .map(|f| std::fs::canonicalize(&f).unwrap_or(f))
        .collect();
    queue_imports(
        &app,
        &state.jobs,
        &state.queued,
        &state.status,
        files,
        Job::Import,
    )
    .map_err(err)?;
    Ok(n)
}

/// Returns at once with `Starting`; the microphone opens on a thread and the
/// `lake://recording` event says when audio is flowing (or why it is not).
#[tauri::command]
fn start_recording(app: AppHandle, state: State<AppState>) -> CmdResult<RecordingStatus> {
    {
        let mut slot = state.recording.lock().unwrap();
        if !matches!(*slot, RecSlot::Idle) {
            return Ok(recording_status(&slot));
        }
        *slot = RecSlot::Starting;
    }
    let _ = app.emit("lake://recording", &RecordingStatus::Starting);
    let path = recording_path(&state.lib);
    let shared = state.recording.clone();
    let primed = state.primed.clone();
    std::thread::spawn(move || {
        let input = match primed.lock().unwrap().take() {
            Some(p) => Ok(p),
            None => lake_audio::capture::PreparedInput::open(None),
        };
        // in a protected library the take is locked as it is written
        let started = match input.and_then(|p| lake_core::library::start_take(p, &path)) {
            Ok(r) => r,
            Err(e) => {
                *shared.lock().unwrap() = RecSlot::Idle;
                let _ = app.emit(
                    "lake://recording",
                    &RecordingStatus::Failed {
                        message: format!("{e:#}"),
                    },
                );
                return;
            }
        };
        {
            let mut slot = shared.lock().unwrap();
            if !matches!(*slot, RecSlot::Starting) {
                // stopped while the microphone was still opening
                if let Ok(rec) = started.stop() {
                    let _ = std::fs::remove_file(rec.path);
                }
                return;
            }
            *slot = RecSlot::Live(ActiveRecording {
                recorder: started,
                started_at: jiff::Timestamp::now().to_string(),
            });
        }
        // the ticker keeps the UI's clock and waveform moving
        loop {
            let st = recording_status(&shared.lock().unwrap());
            let _ = app.emit("lake://recording", &st);
            if !matches!(st, RecordingStatus::Recording { .. }) {
                break;
            }
            std::thread::sleep(RECORDING_TICK);
        }
    });
    Ok(RecordingStatus::Starting)
}

/// Hovering Record: make sure the microphone is looked up and ready.
#[tauri::command]
fn prime_recording(state: State<AppState>) -> CmdResult<()> {
    if state.primed.lock().unwrap().is_none() {
        prime_input(&state.primed);
    }
    Ok(())
}

#[tauri::command]
fn stop_recording(app: AppHandle, state: State<AppState>) -> CmdResult<RecordingResult> {
    let active = std::mem::replace(&mut *state.recording.lock().unwrap(), RecSlot::Idle);
    let _ = app.emit("lake://recording", &RecordingStatus::Idle);
    prime_input(&state.primed);
    let active = match active {
        RecSlot::Live(a) => a,
        // still opening: the start thread sees Idle and throws the take away
        RecSlot::Starting => {
            return Ok(RecordingResult {
                duration_ms: 0,
                imported: false,
            })
        }
        // a second Stop (a double click, the key and the button together):
        // the take was handled by the first one
        RecSlot::Idle => {
            return Ok(RecordingResult {
                duration_ms: 0,
                imported: false,
            })
        }
    };
    let rec = active.recorder.stop().map_err(err)?;
    // a locked take gets the sizes its header could not have while it was written
    lake_core::library::finish_take(&rec.path).map_err(err)?;
    if rec.duration_ms < MIN_RECORDING_MS {
        let _ = std::fs::remove_file(&rec.path);
        return Ok(RecordingResult {
            duration_ms: rec.duration_ms,
            imported: false,
        });
    }
    *state.queued.lock().unwrap() += 1;
    let queued = *state.queued.lock().unwrap();
    set_status(
        &app,
        &state.status,
        Status::Working {
            queued,
            memory_id: None,
            stage: "queued".into(),
            fraction: 0.0,
            message: "Recording saved".into(),
        },
    );
    state.jobs.send(Job::ImportOwned(rec.path)).map_err(err)?;
    Ok(RecordingResult {
        duration_ms: rec.duration_ms,
        imported: true,
    })
}

#[tauri::command]
fn recording_state(state: State<AppState>) -> CmdResult<RecordingStatus> {
    Ok(recording_status(&state.recording.lock().unwrap()))
}

#[tauri::command]
fn resume_memory(state: State<AppState>, id: String) -> CmdResult<()> {
    let dir = locate(&state, &id)?;
    if !state.inflight.lock().unwrap().insert(dir.clone()) {
        return Ok(()); // already queued or running
    }
    *state.queued.lock().unwrap() += 1;
    state.jobs.send(Job::Resume(dir)).map_err(err)
}

/// A query's vector, made before the index is locked, handed to the search as its embedder.
struct Embedded {
    id: String,
    query: Vec<f32>,
}

impl Embedder for Embedded {
    fn id(&self) -> &str {
        &self.id
    }
    fn embed_passages(&self, _texts: &[&str]) -> anyhow::Result<Vec<Vec<f32>>> {
        anyhow::bail!("a search does not embed passages")
    }
    fn embed_query(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
        Ok(self.query.clone())
    }
}

// Off the main thread (`async`): a search is asked for as the person types,
// and the window must keep taking keys while one runs.
#[tauri::command(async)]
fn search(
    state: State<AppState>,
    query: String,
    since: Option<String>,
) -> CmdResult<Vec<SearchHit>> {
    // "Past week" and the like: only memories recorded from `since` on
    let period = lake_core::search::Period {
        since: match since.as_deref() {
            Some(s) => Some(s.parse().map_err(|e| format!("since: {e}"))?),
            None => None,
        },
        until: None,
    };
    let turn = state.searches.fetch_add(1, Ordering::SeqCst) + 1;
    let newest = || state.searches.load(Ordering::SeqCst) == turn;
    // By meaning too while the model is in memory. When it is not, or is
    // being loaded right now (the slot is held for that second or two), this
    // search answers by words at once and the model is there for the next one.
    let router = match state.router.try_lock() {
        Ok(mut cell) => {
            if cell.router.is_some() {
                cell.used = Some(std::time::Instant::now());
            }
            Some(cell.router.clone())
        }
        Err(_) => None,
    };
    if matches!(router, Some(None)) && router_installed(&state.lib) {
        let lib = state.lib.clone();
        let slot = state.router.clone();
        std::thread::spawn(move || {
            router_of(&lib, &slot);
        });
    }
    // The query's vector is made before the index is locked, so the rest of
    // the app is not kept waiting for it; a search that a newer one has
    // overtaken skips the work, since its answer would be dropped.
    let embedded = match router.flatten() {
        Some(r) if newest() => r.embed_query(&query).ok().map(|v| Embedded {
            id: Embedder::id(r.as_ref()).to_string(),
            query: v,
        }),
        _ => None,
    };
    if !newest() {
        return Ok(Vec::new());
    }
    let embedder = embedded.as_ref().map(|e| e as &dyn Embedder);
    *state.last_search.lock().unwrap() = Some((query.trim().to_string(), embedder.is_none()));
    state
        .index
        .lock()
        .unwrap()
        .search_in(&query, lake_core::index::LISTED, embedder, &period)
        .map_err(err)
}

/// Keeps a search and the results opened from it, on this computer, unless
/// the person switched that off. Says whether it was kept. Noted again with
/// the same `at` as results are opened, it stays one line.
#[tauri::command]
fn note_search(
    state: State<AppState>,
    at: String,
    query: String,
    shown: Vec<lake_core::searches::Shown>,
    opened: Vec<lake_core::searches::Opened>,
    since: Option<String>,
) -> CmdResult<bool> {
    let by_words = state
        .last_search
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(q, by_words)| q == query.trim() && *by_words);
    lake_core::searches::note(
        &state.lib,
        &at,
        &query,
        &shown,
        &opened,
        by_words,
        since.as_deref(),
    )
    .map_err(err)
}

/// How many deleted memories are in the trash, after what is past its
/// thirty days has gone.
#[tauri::command]
fn trash_count(state: State<AppState>) -> CmdResult<usize> {
    lake_core::trash::sweep(&state.lib).map_err(err)?;
    Ok(lake_core::trash::list(&state.lib).map_err(err)?.len())
}

/// Removes everything in the trash for good. Returns how many memories went.
#[tauri::command]
fn empty_trash(state: State<AppState>) -> CmdResult<usize> {
    lake_core::trash::empty(&state.lib).map_err(err)
}

/// How many searches are kept.
#[tauri::command]
fn searches_kept(state: State<AppState>) -> CmdResult<usize> {
    Ok(lake_core::searches::list(&state.lib).map_err(err)?.len())
}

/// Forgets every kept search. Returns how many there were.
#[tauri::command]
fn clear_searches(state: State<AppState>) -> CmdResult<usize> {
    lake_core::searches::clear(&state.lib).map_err(err)
}

/// A memory is open, so a label click may follow: load the sorting model now
/// in the background (1 to 2 s) if it was unloaded while idle. Returns at once.
#[tauri::command]
fn warm_router(state: State<AppState>) -> CmdResult<()> {
    let ready = state.router.lock().unwrap().router.is_some();
    if !ready && router_installed(&state.lib) {
        let lib = state.lib.clone();
        let slot = state.router.clone();
        std::thread::spawn(move || {
            router_of(&lib, &slot);
        });
    }
    Ok(())
}

/// Turn a label on (`true`) or off (`false`) by hand, or hand it back to Lake
/// (`null`). Lake learns from it when the router is loaded.
#[tauri::command]
fn set_label(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    label: String,
    on: Option<bool>,
) -> CmdResult<Memory> {
    let router = router_of(&state.lib, &state.router);
    let m = {
        let index = state.index.lock().unwrap();
        lake_core::edit::set_label(
            &state.lib,
            &index,
            router.as_deref().map(|r| r as &dyn Router),
            &id,
            &label,
            on,
        )
        .map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    Ok(m)
}

#[tauri::command]
fn set_done(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    todo: String,
    done: bool,
) -> CmdResult<Memory> {
    let m = {
        let index = state.index.lock().unwrap();
        lake_core::edit::set_done(&state.lib, &index, &id, &todo, done).map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    Ok(m)
}

/// The rules, in the order they are tried, and what is wrong in the files.
#[tauri::command]
fn list_rules(state: State<AppState>) -> CmdResult<lake_core::rules::Listing> {
    // the folder is shown from the screen, so it has to be there
    let _ = std::fs::create_dir_all(state.lib.rules_dir());
    let index = state.index.lock().unwrap();
    lake_core::rules::list(&state.lib, &index).map_err(err)
}

#[tauri::command]
fn set_rule_on(
    state: State<AppState>,
    rule: String,
    on: bool,
) -> CmdResult<lake_core::rules::Listing> {
    lake_core::rules::set_on(&state.lib, &rule, on).map_err(err)?;
    let index = state.index.lock().unwrap();
    lake_core::rules::list(&state.lib, &index).map_err(err)
}

/// Make a label of the person's own; without a colour it takes the one used least.
#[tauri::command]
fn add_label(
    state: State<AppState>,
    name: String,
    color: Option<u8>,
) -> CmdResult<lake_core::labels::Label> {
    lake_core::labels::add(&state.lib, &name, color).map_err(err)
}

/// Remove a label of the person's own. Memories that carry it are not rewritten.
#[tauri::command]
fn remove_label(state: State<AppState>, id: String) -> CmdResult<()> {
    lake_core::labels::remove(&state.lib, &id).map_err(err)
}

/// Save a rule made on the Rules page: a new one, or a change to one made there.
#[tauri::command]
fn save_rule(
    state: State<AppState>,
    rule: lake_core::rules::Simple,
) -> CmdResult<lake_core::rules::Listing> {
    lake_core::rules::save(&state.lib, &rule).map_err(err)?;
    let index = state.index.lock().unwrap();
    lake_core::rules::list(&state.lib, &index).map_err(err)
}

/// Remove a rule made on the Rules page.
#[tauri::command]
fn delete_rule(state: State<AppState>, rule: String) -> CmdResult<lake_core::rules::Listing> {
    lake_core::rules::delete(&state.lib, &rule).map_err(err)?;
    let index = state.index.lock().unwrap();
    lake_core::rules::list(&state.lib, &index).map_err(err)
}

/// Try a rule on a memory without sending or writing anything.
#[tauri::command]
fn try_rule(
    state: State<AppState>,
    id: String,
    rule: String,
) -> CmdResult<lake_core::rules::Tried> {
    let index = state.index.lock().unwrap();
    lake_core::rules::try_rule(&state.lib, &index, &id, &rule).map_err(err)
}

/// What rules did, newest first: to one memory, or anywhere.
#[tauri::command]
fn rule_activity(
    state: State<AppState>,
    id: Option<String>,
    limit: usize,
) -> CmdResult<Vec<lake_core::rules::Activity>> {
    let index = state.index.lock().unwrap();
    lake_core::rules::activity(&state.lib, &index, id.as_deref(), limit).map_err(err)
}

/// Take back what a rule added to a memory.
#[tauri::command]
fn undo_rule(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    rule: String,
) -> CmdResult<Memory> {
    let m = {
        let index = state.index.lock().unwrap();
        lake_core::rules::undo(&state.lib, &index, &id, &rule).map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    Ok(m)
}

/// The values a step that waits for the person's yes would send.
#[tauri::command]
fn step_values(
    state: State<AppState>,
    id: String,
    rule: String,
) -> CmdResult<Vec<lake_core::rules::made::Field>> {
    lake_core::rules::waiting_values(&state.lib, &id, &rule).map_err(err)
}

/// Change one of the values a waiting step would send.
#[tauri::command]
fn set_step_value(
    state: State<AppState>,
    id: String,
    rule: String,
    name: String,
    value: serde_json::Value,
) -> CmdResult<Vec<lake_core::rules::made::Field>> {
    lake_core::rules::set_value(&state.lib, &id, &rule, &name, value).map_err(err)
}

/// What the person decided about a step of a rule that stopped for them:
/// `send` (with `stop_asking`), `dont_send`, `retry` (from `step`, or from
/// where it stopped) or `done` (a step that may have run did).
#[tauri::command]
fn answer_step(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    rule: String,
    answer: String,
    step: Option<usize>,
    stop_asking: Option<bool>,
) -> CmdResult<Memory> {
    let m = {
        let index = state.index.lock().unwrap();
        let (lib, i) = (&state.lib, &*index);
        match answer.as_str() {
            "send" => lake_core::rules::approve(lib, i, &id, &rule, stop_asking.unwrap_or(false)),
            "dont_send" => lake_core::rules::reject(lib, i, &id, &rule),
            "retry" => lake_core::rules::retry(lib, i, &id, &rule, step),
            "done" => lake_core::rules::mark_done(lib, i, &id, &rule),
            other => Err(anyhow::anyhow!("{other} is not an answer to a step")),
        }
        .map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    Ok(m)
}

/// The prompts the person keeps to start a rule's prompt from.
#[tauri::command]
fn list_prompts(state: State<AppState>) -> CmdResult<Vec<lake_core::prompts::Prompt>> {
    lake_core::prompts::list(&state.lib).map_err(err)
}

#[tauri::command]
fn save_prompt(
    state: State<AppState>,
    name: String,
    text: String,
) -> CmdResult<Vec<lake_core::prompts::Prompt>> {
    lake_core::prompts::save(&state.lib, &name, &text).map_err(err)?;
    lake_core::prompts::list(&state.lib).map_err(err)
}

#[tauri::command]
fn remove_prompt(
    state: State<AppState>,
    name: String,
) -> CmdResult<Vec<lake_core::prompts::Prompt>> {
    lake_core::prompts::remove(&state.lib, &name).map_err(err)?;
    lake_core::prompts::list(&state.lib).map_err(err)
}

/// Every connection Lake has, with how it is set up and today's use.
#[tauri::command]
fn list_connections(state: State<AppState>) -> CmdResult<Vec<lake_core::connections::Status>> {
    let index = state.index.lock().unwrap();
    lake_core::connections::list(&state.lib, Some(&index)).map_err(err)
}

/// Try a key the person pasted (or the kept one) without keeping anything.
#[tauri::command(async)]
fn test_connection(state: State<AppState>, id: String, key: Option<String>) -> CmdResult<String> {
    lake_core::connections::test(&state.lib, &id, key.as_deref()).map_err(err)
}

/// What a "choose" step of setup offers, fetched with the pasted or kept key.
#[tauri::command(async)]
fn connection_choices(
    state: State<AppState>,
    id: String,
    step: String,
    key: Option<String>,
) -> CmdResult<Vec<lake_core::connections::Choice>> {
    lake_core::connections::choices(&state.lib, &id, &step, key.as_deref()).map_err(err)
}

/// Finish setup: the key goes to the keychain only if the service takes it.
#[tauri::command(async)]
fn connect(
    state: State<AppState>,
    id: String,
    key: Option<String>,
    settings: std::collections::BTreeMap<String, String>,
    caps: std::collections::BTreeMap<String, u32>,
) -> CmdResult<String> {
    let note =
        lake_core::connections::connect(&state.lib, &id, key.as_deref(), &settings).map_err(err)?;
    for (name, cap) in caps {
        lake_core::connections::set_cap(&state.lib, &id, &name, cap).map_err(err)?;
    }
    Ok(note)
}

/// Turn a connection off; with `forget`, delete its key and choices too.
#[tauri::command]
fn disconnect(state: State<AppState>, id: String, forget: bool) -> CmdResult<()> {
    match forget {
        true => lake_core::connections::forget(&state.lib, &id),
        false => lake_core::connections::off(&state.lib, &id),
    }
    .map_err(err)
}

/// Open the service's own page where a key is made, in the browser. Only
/// the page the connection itself names can be opened this way.
#[tauri::command]
fn open_key_page(app: AppHandle, id: String) -> CmdResult<()> {
    use lake_core::connections::SetupStep;
    use tauri_plugin_opener::OpenerExt;
    let connection = lake_core::connections::find(&id).ok_or("no such connection")?;
    let page = connection.setup().into_iter().find_map(|s| match s {
        SetupStep::Key { page, .. } => Some(page),
        SetupStep::Choose { .. } => None,
    });
    let page = page
        .filter(|p| p.starts_with("https://"))
        .ok_or("it has no key page")?;
    app.opener().open_url(page, None::<&str>).map_err(err)
}

#[derive(Serialize)]
pub struct PluginList {
    folder: String,
    scripts_folder: String,
    /// The files in the scripts folder, which `script.run` may start.
    scripts: Vec<String>,
    plugins: Vec<lake_core::plugins::Plugin>,
}

#[tauri::command]
fn list_plugins(state: State<AppState>) -> PluginList {
    let folders = [state.lib.plugins_dir(), state.lib.scripts_dir()];
    for folder in &folders {
        let _ = std::fs::create_dir_all(folder);
    }
    let [folder, scripts_folder] = folders.map(|f| f.to_string_lossy().into_owned());
    let mut scripts: Vec<String> = std::fs::read_dir(state.lib.scripts_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    scripts.sort();
    PluginList {
        folder,
        scripts_folder,
        scripts,
        plugins: lake_core::plugins::load(&state.lib),
    }
}

#[tauri::command]
fn set_title(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    title: String,
) -> CmdResult<Memory> {
    let m = {
        let index = state.index.lock().unwrap();
        lake_core::edit::set_title(&state.lib, &index, &id, &title).map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    Ok(m)
}

/// Names a speaker ("me" for the wearer, "" to unname). Lake remembers the
/// voice and relabels other memories where it speaks.
#[tauri::command]
fn name_speaker(
    app: AppHandle,
    state: State<AppState>,
    id: String,
    speaker: String,
    name: String,
) -> CmdResult<MemoryDetail> {
    let dir = locate(&state, &id)?;
    let changed = {
        let index = state.index.lock().unwrap();
        lake_core::edit::name_speaker(&state.lib, &index, &dir, &speaker, &name).map_err(err)?
    };
    let _ = app.emit("lake://memory-updated", &id);
    if changed > 0 {
        let _ = app.emit("lake://memory-updated", "");
    }
    get_memory(state, id)
}

#[tauri::command]
fn known_voices(state: State<AppState>) -> CmdResult<Vec<VoiceView>> {
    let book = lake_core::speakers::VoiceBook::load(&state.lib.root).map_err(err)?;
    Ok(book
        .voices
        .into_iter()
        .map(|v| VoiceView {
            me: v.id == lake_core::speakers::ME,
            id: v.id,
            name: v.name,
            samples: v.samples,
        })
        .collect())
}

/// Renames a remembered person in every memory.
#[tauri::command]
fn rename_voice(
    app: AppHandle,
    state: State<AppState>,
    voice: String,
    name: String,
) -> CmdResult<()> {
    {
        let index = state.index.lock().unwrap();
        lake_core::edit::rename_voice(&state.lib, &index, &voice, &name).map_err(err)?;
    }
    let _ = app.emit("lake://memory-updated", "");
    Ok(())
}

#[tauri::command]
fn forget_voice(app: AppHandle, state: State<AppState>, voice: String) -> CmdResult<()> {
    {
        let index = state.index.lock().unwrap();
        lake_core::edit::forget_voice(&state.lib, &index, &voice).map_err(err)?;
    }
    let _ = app.emit("lake://memory-updated", "");
    Ok(())
}

#[tauri::command]
fn delete_memory(app: AppHandle, state: State<AppState>, id: String) -> CmdResult<()> {
    {
        let index = state.index.lock().unwrap();
        lake_core::edit::delete(&state.lib, &index, &id).map_err(err)?;
    }
    let _ = app.emit("lake://memory-updated", &id);
    Ok(())
}

#[tauri::command]
fn models_status(state: State<AppState>) -> CmdResult<Vec<lake_ml::models::ModelStatus>> {
    Ok(ModelManager::new(state.lib.models_dir())
        .map_err(err)?
        .status())
}

#[tauri::command]
fn pull_model(app: AppHandle, state: State<AppState>, id: String) -> CmdResult<()> {
    if !state.pulling.lock().unwrap().insert(id.clone()) {
        return Ok(()); // already downloading: the caller follows its progress events
    }
    let models_dir = state.lib.models_dir();
    let status = state.status.clone();
    let jobs = state.jobs.clone();
    let pulling = state.pulling.clone();
    std::thread::spawn(move || {
        struct Done(Arc<Mutex<std::collections::HashSet<String>>>, String);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.lock().unwrap().remove(&self.1);
            }
        }
        let _done = Done(pulling, id.clone());
        let mm = match ModelManager::new(&models_dir) {
            Ok(m) => m,
            Err(e) => {
                set_status(
                    &app,
                    &status,
                    Status::Attention {
                        message: format!("{e:#}"),
                        action: None,
                    },
                );
                return;
            }
        };
        let app2 = app.clone();
        let id2 = id.clone();
        let mut on = move |step: lake_ml::models::PullStep, done: u64, total: u64| {
            let _ = app2.emit(
                "lake://model-progress",
                serde_json::json!({ "id": id2, "step": step, "done": done, "total": total }),
            );
        };
        match mm.pull(&id, &mut on) {
            Ok(_) => {
                let _ = app.emit(
                    "lake://model-progress",
                    serde_json::json!({ "id": id, "done": 1, "total": 1, "finished": true }),
                );
                let _ = app.emit("lake://models-changed", ());
                set_status(&app, &status, Status::Ready);
                let _ = jobs.send(Job::Retry);
            }
            Err(e) => {
                let _ = app.emit(
                    "lake://model-progress",
                    serde_json::json!({ "id": id, "error": format!("{e:#}") }),
                );
                set_status(
                    &app,
                    &status,
                    Status::Attention {
                        message: format!("Model download failed: {e:#}"),
                        action: Some("retry-model".into()),
                    },
                );
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn get_config(state: State<AppState>) -> CmdResult<Config> {
    state.lib.config().map_err(err)
}

#[tauri::command]
fn set_config(state: State<AppState>, config: Config) -> CmdResult<Config> {
    config.save(&state.lib.config_path()).map_err(err)?;
    Ok(config)
}

#[tauri::command]
fn export_all(state: State<AppState>) -> CmdResult<usize> {
    let cfg = state.lib.config().map_err(err)?;
    if !cfg.export.enabled || cfg.export.path.trim().is_empty() {
        return Err("Export is not configured".into());
    }
    let index = state.index.lock().unwrap();
    let mut n = 0;
    for dir in state.lib.memory_dirs() {
        let mut m = Library::read_memory(&dir).map_err(err)?;
        let t = Library::read_transcript(&dir).map_err(err)?;
        let exported = lake_core::pipeline::export_unless_held(
            &state.lib,
            &index,
            &cfg,
            &dir,
            &mut m,
            t.as_ref(),
        );
        if let Ok(rec) = exported {
            m.mark("export", if rec.is_some() { "done" } else { "held" }, None);
            Library::write_memory(&dir, &m).map_err(err)?;
            index.upsert(&dir, &m, t.as_ref()).map_err(err)?;
            n += rec.is_some() as usize;
        }
    }
    Ok(n)
}

#[tauri::command]
fn reindex(state: State<AppState>) -> CmdResult<usize> {
    state.index.lock().unwrap().rebuild(&state.lib).map_err(err)
}

/// `path` as the disk has it, links followed. Of a path that is not there
/// yet, the part that exists is resolved and the rest kept as written; one
/// that climbs with `..` is refused.
fn resolved(path: &Path) -> Option<PathBuf> {
    if let Ok(p) = std::fs::canonicalize(path) {
        return Some(p);
    }
    let climbs = path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));
    if !path.is_absolute() || climbs {
        return None;
    }
    // the part that exists is spelled the way the disk spells it, so that
    // a path that is not there yet compares with one that is
    let mut rest = Vec::new();
    let mut at = path;
    while let (Some(parent), Some(name)) = (at.parent(), at.file_name()) {
        rest.push(name);
        if let Ok(p) = std::fs::canonicalize(parent) {
            return Some(rest.iter().rev().fold(p, |p, n| p.join(n)));
        }
        at = parent;
    }
    Some(path.to_path_buf())
}

/// Whether `path` is one of `roots` or lies inside one.
fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(path) = resolved(path) else {
        return false;
    };
    roots
        .iter()
        .filter_map(|r| resolved(r))
        .any(|r| path.starts_with(r))
}

/// The folders the window may be shown in the file manager: the library
/// and the folder notes are exported to.
fn revealable(lib: &Library) -> Vec<PathBuf> {
    let mut roots = vec![lib.root.clone()];
    if let Ok(cfg) = lib.config() {
        let notes = cfg.export.path.trim();
        if !notes.is_empty() {
            roots.push(PathBuf::from(notes));
        }
    }
    roots
}

/// Lets the window load files (the player's audio) from `dirs` and from
/// nowhere else: `tauri.conf.json` allows the asset protocol nothing. Each
/// folder is allowed as written and as the disk has it, since a request is
/// judged with its links followed.
fn allow_assets<R: tauri::Runtime>(app: &AppHandle<R>, dirs: &[PathBuf]) -> tauri::Result<()> {
    let scope = app.asset_protocol_scope();
    for dir in dirs {
        scope.allow_directory(dir, true)?;
        if let Ok(real) = std::fs::canonicalize(dir) {
            scope.allow_directory(real, true)?;
        }
    }
    Ok(())
}

#[tauri::command]
fn reveal(state: State<AppState>, path: String) -> CmdResult<()> {
    let p = Path::new(&path);
    let dir = if p.is_dir() {
        p.to_path_buf()
    } else {
        p.parent().map(|d| d.to_path_buf()).unwrap_or_default()
    };
    if !inside(&dir, &revealable(&state.lib)) {
        return Err(format!(
            "{} is outside your library and your notes folder",
            dir.display()
        ));
    }
    open::that_detached(&dir).map_err(err)
}

/// Why Lake must not restart right now, in words for the person; `None` when
/// it is idle. Restarting mid-way would lose a recording, an import or a
/// model download.
fn busy_reason(state: &AppState, sync: &device::SyncState) -> Option<&'static str> {
    if !matches!(*state.recording.lock().unwrap(), RecSlot::Idle) {
        return Some("Lake will update after you stop recording.");
    }
    if sync.running() {
        return Some("Lake will update when the Droplet has finished syncing.");
    }
    if *state.queued.lock().unwrap() > 0
        || matches!(*state.status.lock().unwrap(), Status::Working { .. })
    {
        return Some("Lake will update when the import finishes.");
    }
    if !state.pulling.lock().unwrap().is_empty() {
        return Some("Lake will update when the model download finishes.");
    }
    None
}

#[tauri::command]
fn update_info(updates: State<Arc<Updates>>) -> updates::UpdateInfo {
    updates.info()
}

#[tauri::command]
async fn update_check(
    app: AppHandle,
    updates: State<'_, Arc<Updates>>,
) -> CmdResult<updates::UpdateInfo> {
    Ok(updates.check(&app, updates::Ask::Look).await)
}

/// Install update, pressed after Check now found a version: download it.
/// It is verified like any other and then waits for Restart to update.
#[tauri::command]
async fn update_download(
    app: AppHandle,
    updates: State<'_, Arc<Updates>>,
) -> CmdResult<updates::UpdateInfo> {
    Ok(updates.check(&app, updates::Ask::Fetch).await)
}

#[tauri::command]
fn update_set_prefs(
    app: AppHandle,
    updates: State<Arc<Updates>>,
    auto: Option<bool>,
    channel: Option<updates::rules::Channel>,
) -> updates::UpdateInfo {
    updates.set_prefs(&app, auto, channel);
    updates.info()
}

/// Install the downloaded update and reopen Lake. Refused while Lake is busy.
#[tauri::command]
fn update_restart(
    app: AppHandle,
    state: State<AppState>,
    sync: State<device::SyncState>,
    updates: State<Arc<Updates>>,
) -> CmdResult<()> {
    if let Some(why) = busy_reason(&state, &sync) {
        return Err(why.into());
    }
    updates.install_and_restart(&app)
}

/// Whether Lake opens when the person logs in to this computer.
#[tauri::command]
fn login_item() -> login_item::LoginItemInfo {
    login_item::info()
}

#[tauri::command]
fn set_login_item(enabled: bool) -> CmdResult<login_item::LoginItemInfo> {
    login_item::set(enabled)
}

/// The worker: loads the engines once, then processes jobs forever.
fn worker(
    app: AppHandle,
    lib: Library,
    jobs: std::sync::mpsc::Receiver<Job>,
    queued: Arc<Mutex<usize>>,
    status: Arc<Mutex<Status>>,
    inflight: Inflight,
    router_slot: RouterSlot,
) {
    let done = |job: &Job| {
        if let Some(k) = job_key(job) {
            inflight.lock().unwrap().remove(k);
        }
    };
    let index = match Index::open(&lib) {
        Ok(i) => i,
        Err(e) => {
            set_status(
                &app,
                &status,
                Status::Attention {
                    message: format!("Cannot open the library index: {e:#}"),
                    action: None,
                },
            );
            return;
        }
    };
    // Memories from before Lake kept a hash of each source get one now, so
    // importing one of those files again is recognised (reads each once).
    match lake_core::pipeline::backfill_source_hashes(&index) {
        Ok(0) => {}
        Ok(n) => tracing::info!("recorded the source hash of {n} older memories"),
        Err(e) => tracing::warn!("source hashes: {e:#}"),
    }
    // Likewise the passages search looks in (reads each transcript once).
    match lake_core::pipeline::backfill_passages(&index) {
        Ok(0) => {}
        Ok(n) => tracing::info!("indexed the moments of {n} older memories"),
        Err(e) => tracing::warn!("passage index: {e:#}"),
    }
    // And their vectors, so search finds them by meaning: only when some are
    // missing is the model loaded for it (about 12 s per hour of speech).
    if router_installed(&lib) {
        let missing = lib
            .config()
            .ok()
            .and_then(|cfg| index.passages_without_vectors(&cfg.models.router).ok())
            .unwrap_or(0);
        if missing > 0 {
            if let Some(router) = router_of(&lib, &router_slot) {
                match index.embed_passages(router.as_ref(), None, &mut |_, _| {}) {
                    Ok(n) => tracing::info!("made the search vectors of {n} passages"),
                    Err(e) => tracing::warn!("search vectors: {e:#}"),
                }
            }
        }
    }
    let mut transcriber: Option<Box<dyn Transcriber>> = None;
    let mut diarizer: Option<Box<dyn lake_core::speakers::Diarizer>> = None;
    // the speaker models are fetched once per run, quietly, when missing
    let mut speaker_models_fetching = false;
    let mut backfilled = false;
    // first-sentence titles until a title model is found in the library
    let mut enricher = TitlingEnricher::new(None);
    let mut titled = false;
    // jobs that could not run because the speech model was missing
    let mut pending: Vec<Job> = Vec::new();
    let mut backlog: std::collections::VecDeque<Job> = std::collections::VecDeque::new();
    // Memories from before the router (or before its model was downloaded)
    // are sorted in the background, after anything the user asked for.
    let catch_up = |backlog: &mut std::collections::VecDeque<Job>| {
        if !router_installed(&lib) {
            return;
        }
        let mut n = 0;
        for dir in unsorted(&lib) {
            if inflight.lock().unwrap().insert(dir.clone()) {
                backlog.push_back(Job::Route(dir));
                n += 1;
            }
        }
        if n > 0 {
            tracing::info!("sorting {n} older memories");
            *queued.lock().unwrap() += n;
        }
    };
    // memories an older Lake gave a label this one no longer has lose it
    match lake_core::edit::settle_all(&lib, &index) {
        Ok(0) => {}
        Ok(n) => tracing::info!("settled the labels of {n} memories"),
        Err(e) => tracing::warn!("settling labels: {e:#}"),
    }
    catch_up(&mut backlog);
    // ... and those whose speakers an older Lake labelled are labelled again
    // (not counted: it only queues the memories it finds)
    backlog.push_back(Job::Backfill);
    loop {
        let job = match backlog.pop_front() {
            Some(j) => j,
            None => match jobs.recv() {
                Ok(j) => j,
                Err(_) => break,
            },
        };
        if matches!(job, Job::Backfill) {
            // after the speaker models arrive no import may follow: load here
            if diarizer.is_none() {
                if let Ok(cfg) = lib.config() {
                    if cfg.models.speakers {
                        diarizer = load_diarizer(&lib, &cfg).ok();
                    }
                }
            }
            if diarizer.is_some() {
                backfilled = true;
                let dirs = speakers_backlog(&lib);
                if !dirs.is_empty() {
                    tracing::info!("labelling speakers in {} earlier memories", dirs.len());
                }
                *queued.lock().unwrap() += dirs.len();
                backlog.extend(dirs.into_iter().map(Job::Resume));
            }
            continue;
        }
        if matches!(job, Job::Retry) {
            transcriber = None;
            // Each of these left the count when it was set aside; back they
            // come. (Adding, not setting: files dropped meanwhile are counted
            // already and still wait in the channel.)
            *queued.lock().unwrap() += pending.len();
            diarizer = None;
            backlog.extend(pending.drain(..));
            catch_up(&mut backlog);
            // not counted: it only queues the memories it finds
            if !backfilled {
                backlog.push_back(Job::Backfill);
            }
            continue;
        }
        let cfg = match lib.config() {
            Ok(c) => c,
            Err(e) => {
                set_status(
                    &app,
                    &status,
                    Status::Attention {
                        message: format!("Cannot read lake.toml: {e:#}"),
                        action: None,
                    },
                );
                done(&job);
                continue;
            }
        };
        let routing_only = matches!(job, Job::Route(_));
        if transcriber.is_none() && !routing_only {
            match load_transcriber(&lib, &cfg) {
                Ok(t) => transcriber = Some(t),
                Err(e) => {
                    // No speech model yet: bring the file into the library now
                    // (it shows in the timeline as waiting) and transcribe later.
                    let mut quiet = |_: lake_core::pipeline::Progress| {};
                    let key = job_key(&job).cloned();
                    let mut duplicate = None;
                    match ingest_job(&app, &lib, &index, job, &mut quiet, &mut duplicate) {
                        Ok(dir) => {
                            // once: the same audio dropped again is the same memory
                            if inflight.lock().unwrap().insert(dir.clone()) {
                                pending.push(Job::Resume(dir));
                            }
                        }
                        Err(err) => tracing::warn!("import failed: {err:#}"),
                    }
                    if let Some(k) = key {
                        inflight.lock().unwrap().remove(&k);
                    }
                    {
                        let mut q = queued.lock().unwrap();
                        *q = q.saturating_sub(1);
                    }
                    set_status(
                        &app,
                        &status,
                        Status::Attention {
                            message: e,
                            action: Some("download-model".into()),
                        },
                    );
                    announce_duplicate(&app, duplicate);
                    continue;
                }
            }
        }
        if diarizer.is_none() && cfg.models.speakers {
            match load_diarizer(&lib, &cfg) {
                Ok(d) => {
                    diarizer = Some(d);
                    if !backfilled {
                        backfilled = true;
                        backlog.push_back(Job::Backfill);
                    }
                }
                Err(e) if !speaker_models_fetching => {
                    tracing::info!("speaker labels: {e}; downloading the models");
                    speaker_models_fetching = true;
                    fetch_speaker_models(&app, &lib);
                }
                Err(_) => {}
            }
        }
        let router = router_of(&lib, &router_slot);
        if !titled {
            let model = lib.config().ok().and_then(|cfg| {
                let mm = ModelManager::new(lib.models_dir()).ok()?;
                lake_ml::title::load(&mm, &cfg.models.titler)
            });
            if model.is_some() {
                enricher = TitlingEnricher::new(model);
                titled = true;
            }
        }
        let none = NoTranscriber;
        let mut engines = Engines {
            transcriber: match &transcriber {
                Some(t) => t.as_ref(),
                None => &none,
            },
            router: router.as_deref().map(|r| r as &dyn Router),
            enricher: &enricher,
            diarizer: diarizer.as_deref(),
            embedder: router.as_deref().map(|r| r as &dyn Embedder),
        };
        let app2 = app.clone();
        let status2 = status.clone();
        let queued2 = queued.clone();
        let mut on = move |p: lake_core::pipeline::Progress| {
            let q = *queued2.lock().unwrap();
            let s = Status::Working {
                queued: q,
                memory_id: Some(p.memory_id.clone()),
                stage: p.stage.into(),
                fraction: p.fraction,
                message: p.message.clone(),
            };
            *status2.lock().unwrap() = s.clone();
            let _ = app2.emit("lake://status", &s);
            let _ = app2.emit("lake://progress", serde_json::json!({ "memory_id": p.memory_id, "stage": p.stage, "fraction": p.fraction, "message": p.message }));
        };
        let key = job_key(&job).cloned();
        let mut duplicate = None;
        let result = ingest_job(&app, &lib, &index, job, &mut on, &mut duplicate).and_then(|dir| {
            lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)
        });
        {
            let mut q = queued.lock().unwrap();
            *q = q.saturating_sub(1);
        }
        if let Some(k) = key {
            inflight.lock().unwrap().remove(&k);
        }
        match result {
            Ok(m) => {
                let _ = app.emit("lake://memory-updated", &m.id);
            }
            Err(e) => {
                tracing::warn!("import failed: {e:#}");
                let _ = app.emit("lake://memory-updated", "");
                set_status(
                    &app,
                    &status,
                    Status::Attention {
                        message: format!("{e:#}"),
                        action: None,
                    },
                );
                continue;
            }
        }
        if *queued.lock().unwrap() == 0 {
            if router.is_none() && transcriber.is_some() {
                // transcribed, but nothing can be sorted until the model is here
                let mb = ModelManager::new(lib.models_dir())
                    .ok()
                    .and_then(|mm| mm.spec(&cfg.models.router).map(|s| s.size / 1_000_000))
                    .unwrap_or(0);
                set_status(
                    &app,
                    &status,
                    Status::Attention {
                        message: format!("Download the sorting model ({mb} MB) to sort memories by what they are"),
                        action: Some("download-router".into()),
                    },
                );
            } else {
                set_status(&app, &status, Status::Ready);
            }
        }
        announce_duplicate(&app, duplicate);
    }
}

/// Tell the UI that an imported file was in the library already, so it can
/// show that memory. Sent after the status settles: the UI clears passing
/// notices when work ends, and this one should outlast that.
fn announce_duplicate(app: &AppHandle, duplicate: Option<serde_json::Value>) {
    if let Some(d) = duplicate {
        let _ = app.emit("lake://import-duplicate", d);
    }
}

/// The memory folder a job works on: an import is copied into the library
/// first (its own file removed if Lake made it, a Droplet clip noted as
/// imported), so it is in the timeline before any model runs.
fn ingest_job(
    app: &AppHandle,
    lib: &Library,
    index: &Index,
    job: Job,
    on: lake_core::pipeline::OnProgress,
    duplicate: &mut Option<serde_json::Value>,
) -> anyhow::Result<PathBuf> {
    let (path, owned, asked) = match job {
        Job::Resume(dir) | Job::Route(dir) => return Ok(dir),
        Job::Import(p) => (p, false, true),
        Job::ImportOwned(p) => (p, true, true),
        Job::ImportClip(p) => (p, false, false),
        Job::Retry | Job::Backfill => anyhow::bail!("not an import"),
    };
    let ingested = lake_core::pipeline::ingest(lib, index, &path, on)?;
    let dir = ingested.dir;
    if owned {
        let _ = std::fs::remove_file(&path);
    }
    device::note_imported(&path);
    if let Ok(id) = Library::id_from_dir(&dir) {
        if ingested.duplicate && asked {
            // the same audio is in the library already: show that memory
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            tracing::info!("{name} is already in the library as {id}");
            *duplicate = Some(serde_json::json!({ "id": id, "name": name }));
        }
        let _ = app.emit("lake://memory-updated", &id);
    }
    Ok(dir)
}

fn load_transcriber(lib: &Library, cfg: &Config) -> Result<Box<dyn Transcriber>, String> {
    let mm = ModelManager::new(lib.models_dir()).map_err(err)?;
    let id = cfg.models.transcriber.clone();
    let spec = mm
        .spec(&id)
        .ok_or_else(|| format!("Unknown speech model '{id}' in lake.toml"))?
        .clone();
    if !mm.installed(&id) {
        return Err(format!(
            "Download the speech model ({} MB) to start transcribing",
            spec.size / 1_000_000
        ));
    }
    let vad = if mm.installed(&cfg.models.vad) {
        mm.spec(&cfg.models.vad).and_then(|s| {
            s.files
                .get("model")
                .map(|f| mm.path(&cfg.models.vad).join(f))
        })
    } else {
        None
    };
    #[cfg(feature = "sherpa")]
    {
        let t = lake_ml::sherpa::SherpaTranscriber::load(
            &spec,
            &mm.path(&id),
            vad.as_deref(),
            cfg.models.threads,
        )
        .map_err(err)?;
        Ok(Box::new(t))
    }
    #[cfg(not(feature = "sherpa"))]
    {
        let _ = (spec, vad);
        Err("This build has no speech engine".into())
    }
}

#[cfg(feature = "sherpa")]
fn load_diarizer(
    lib: &Library,
    cfg: &Config,
) -> Result<Box<dyn lake_core::speakers::Diarizer>, String> {
    let mm = ModelManager::new(lib.models_dir()).map_err(err)?;
    let d = lake_ml::diarize::load(&mm, cfg.models.threads).map_err(err)?;
    Ok(Box::new(d))
}

#[cfg(not(feature = "sherpa"))]
fn load_diarizer(
    _lib: &Library,
    _cfg: &Config,
) -> Result<Box<dyn lake_core::speakers::Diarizer>, String> {
    Err("This build has no speaker engine".into())
}

/// Downloads the speaker models in the background (33 MB), then has the
/// worker load them and label the memories that came in meanwhile.
fn fetch_speaker_models(app: &AppHandle, lib: &Library) {
    #[cfg(feature = "sherpa")]
    {
        use tauri::Manager;
        let models_dir = lib.models_dir();
        let jobs = app.state::<AppState>().jobs.clone();
        std::thread::spawn(move || {
            let Ok(mm) = ModelManager::new(&models_dir) else {
                return;
            };
            for id in lake_ml::diarize::MODELS {
                if mm.installed(id) {
                    continue;
                }
                if let Err(e) = mm.pull(id, &mut |_, _, _| {}) {
                    tracing::warn!("speaker model {id}: {e:#}");
                    return;
                }
            }
            let _ = jobs.send(Job::Retry);
        });
    }
    #[cfg(not(feature = "sherpa"))]
    let _ = (app, lib);
}

/// Memories transcribed but without speaker labels yet, or labelled by an
/// older diarizer, newest first.
fn speakers_backlog(lib: &Library) -> Vec<PathBuf> {
    let mut v: Vec<(String, PathBuf)> = lib
        .memory_dirs()
        .into_iter()
        .filter_map(|d| {
            let m = Library::read_memory(&d).ok()?;
            let waiting = m
                .stages
                .get("speakers")
                .map(|s| s.state != "done" && s.state != "failed")
                .unwrap_or(true);
            let outdated = m.stage_done("speakers") && !labelled_by_this_lake(&d);
            (m.stage_done("transcribe") && (waiting || outdated)).then(|| (m.created_at.clone(), d))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(_, d)| d).collect()
}

#[cfg(feature = "sherpa")]
fn labelled_by_this_lake(dir: &std::path::Path) -> bool {
    lake_core::pipeline::labelled_by(dir, lake_ml::diarize::ENGINE)
}

#[cfg(not(feature = "sherpa"))]
fn labelled_by_this_lake(_dir: &std::path::Path) -> bool {
    true
}

/// How long a take in the inbox must have lain unwritten before Lake takes
/// it for one that a crash left. A take that is being recorded, by `lake
/// record` or by a second Lake window, is written to more than once a second.
const TAKE_AT_REST: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether nothing wrote to `take` for `rest`. A file whose time cannot be
/// read, or lies in the future, is not at rest.
fn at_rest(take: &Path, rest: std::time::Duration) -> bool {
    std::fs::metadata(take)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age >= rest)
}

/// Takes that a crash or a power cut left in a protected library's inbox.
/// Each is ended (`library::finish_take` keeps every whole piece that was
/// recorded) and then comes in like any other take. A take written to
/// within `rest` is looked at once more after `rest`, and left alone if it
/// is still being written. One with nothing in it, or that cannot be read,
/// stays where it is. So does a take left in a plain library, as before:
/// it is a WAV file a person can open.
fn leftover_takes(lib: &Library, rest: std::time::Duration) -> Vec<PathBuf> {
    if !lib.is_protected() {
        return Vec::new();
    }
    let Ok(inbox) = std::fs::read_dir(lib.root.join("inbox")) else {
        return Vec::new();
    };
    let mut takes: Vec<PathBuf> = inbox
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
        .collect();
    takes.sort();
    if takes.iter().any(|take| !at_rest(take, rest)) {
        std::thread::sleep(rest);
    }
    takes.retain(|take| at_rest(take, rest));
    takes.retain(|take| match lake_core::library::finish_take(take) {
        Ok(Some(frames)) => frames > 0,
        Ok(None) => false,
        Err(e) => {
            tracing::warn!("a take left in the inbox: {e:#}");
            false
        }
    });
    takes
}

fn startup_jobs(lib: &Library, index: &Index) -> Vec<Job> {
    let mut jobs: Vec<Job> = index
        .list(100_000)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.status == "transcribing" || m.status == "labelling")
        .filter_map(|m| lib.find_dir(&m.id))
        .map(Job::Resume)
        .collect();
    // where each Droplet clip already in the library was imported from
    let known: std::collections::HashSet<String> = index
        .list(100_000)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| {
            m.source_name
                .as_deref()
                .is_some_and(|n| n.starts_with("Droplet "))
        })
        .filter_map(|m| lib.find_dir(&m.id))
        .filter_map(|dir| Library::read_memory(&dir).ok())
        .filter_map(|m| m.source.original_path)
        .collect();
    jobs.extend(
        device::unimported_clips(&lib.root, &known)
            .into_iter()
            .map(Job::ImportClip),
    );
    jobs
}

/// Droplet clips from before two things Lake does at import now. Synced
/// before their FLACs carried a seek table: add one, so the player lands
/// where the transcript says (see droplet::add_seek_table). Imported before
/// the Droplet's own bytes were kept in the memory's folder: move them
/// there, so "Show files" shows every file of the clip
/// (clip_note::keep_original).
fn tend_clips(lib: &Library) {
    let Ok(index) = Index::open(lib) else {
        return;
    };
    for m in index.list(100_000).unwrap_or_default() {
        if !m
            .source_name
            .as_deref()
            .is_some_and(|n| n.starts_with("Droplet "))
        {
            continue;
        }
        let Some(dir) = lib.find_dir(&m.id) else {
            continue;
        };
        let Ok(mem) = Library::read_memory(&dir) else {
            continue;
        };
        if let Some(src) = Library::source_file(&dir, &mem) {
            if let Err(e) = lake_audio::droplet::add_seek_table(&src) {
                tracing::warn!("seek table for {}: {e:#}", src.display());
            }
        }
        if let Err(e) = lake_core::clip_note::keep_original(&dir, &mem) {
            tracing::warn!("the Droplet's original of {}: {e:#}", mem.id);
        }
    }
}

/// The library Lake was started on. A plain one is open from the start. A
/// protected one (docs/VAULT.md) stays shut until `unlock_library` is given
/// its passphrase: until then nothing in it is read, there is no
/// [`AppState`], and the window shows only the screen that asks.
struct Door {
    lib: Library,
    /// Held while a passphrase is tried, so two tries cannot open it twice.
    trying: Mutex<()>,
    /// The library is a plain one that the person asked to protect: nothing
    /// of it is started until that is done or called off.
    setup: Mutex<Option<Setup>>,
}

/// How far protecting the library from the app has got.
enum Setup {
    /// Asked for in Settings. Nothing is chosen yet.
    Asked,
    /// A passphrase is chosen and the library's key is made. Nothing is
    /// written yet: the key lives here until the recovery words were typed
    /// back.
    Ready(Box<Prepared>),
    /// The files are being locked, or that stopped with an error.
    Locking,
    /// The library is a protected one that the person asked to make plain
    /// again, or one whose unlocking was cut off: its passphrase is asked
    /// for, and nothing is changed before it is given.
    Off,
    /// The files are being unlocked.
    Unlocking,
}

/// The key made for a library that is about to be protected.
struct Prepared {
    key: lake_core::vault::Key,
    vault: lake_core::vault::Vault,
    /// Which of the 24 words are asked back, counted from 0.
    ask: Vec<usize>,
}

/// Lake starts itself again to protect the library or to make it plain
/// again, so that nothing has the library open while its files change. This
/// variable tells the new start what the person asked for; it is read once
/// and removed.
const SETUP_ENV: &str = "LAKE_LIBRARY_SETUP";
const SETUP_PROTECT: &str = "protect";
const SETUP_UNPROTECT: &str = "unprotect";

/// Whether this start is the one that protects the library: asked for, and
/// the library is a plain one this build can protect.
fn setup_asked(lib: &Library, asked: Option<&str>) -> bool {
    asked == Some(SETUP_PROTECT) && !lib.is_protected() && lake_core::index::can_lock()
}

/// Whether the unlocking of this library's files was started and not
/// finished (`vault::switch::turn_off`): it goes on once the passphrase is
/// given again.
fn unlocking_unfinished(lib: &Library) -> bool {
    use lake_core::vault::switch::TURNING_OFF;
    let state = lib.vault().ok().flatten().and_then(|v| v.state);
    state.as_deref() == Some(TURNING_OFF)
}

/// What this start does before it opens the library, if anything: protect
/// it or make it plain again, as asked in Settings just before, or finish
/// an unlocking that was cut off.
fn setup_of(lib: &Library, asked: Option<&str>) -> Option<Setup> {
    if setup_asked(lib, asked) {
        return Some(Setup::Asked);
    }
    let off = asked == Some(SETUP_UNPROTECT) && lib.is_protected();
    (off || unlocking_unfinished(lib)).then_some(Setup::Off)
}

/// What the window asks before anything else.
#[derive(Serialize, Debug, PartialEq)]
pub struct LibraryLock {
    path: String,
    /// The library's files are locked with a key.
    protected: bool,
    /// Lake has not been given that key yet.
    locked: bool,
    /// Protecting this library was started and cut off, in the app or in a
    /// terminal: some files are locked and some are plain. `unlock_library`
    /// and `unlock_with_touch_id` lock the rest before they open it.
    unfinished: bool,
    /// The library is a plain one waiting to be protected (`prepare_protecting`,
    /// `protect_library`, `cancel_protecting`): nothing else works until then.
    setting_up: bool,
    /// The library is a protected one waiting to be made plain again
    /// (`unprotect_library`, `unprotect_with_touch_id`, `cancel_unprotecting`):
    /// nothing else works until then.
    turning_off: Option<TurningOff>,
    /// A plain library that this build of Lake can protect.
    can_protect: bool,
    /// Whether a fingerprint opens this library on this computer.
    touch_id: TouchId,
    /// For a protected library on a computer whose fingerprint check cannot
    /// be used now: the system's reason, for Settings to show.
    touch_id_why: Option<String>,
}

/// Why the window asks for the passphrase that turns protection off.
#[derive(Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TurningOff {
    /// Asked for in Settings just before this start. Nothing is changed yet
    /// and it can be called off.
    Asked,
    /// The unlocking was started and cut off: some files are plain already,
    /// and the library opens only once the rest are.
    Unfinished,
}

/// Opening a protected library with a fingerprint (Touch ID on a Mac): the
/// library's key is kept in the system's key store, and Lake asks for the
/// fingerprint before it opens the library with it.
#[derive(Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TouchId {
    /// A plain library, or a computer with no fingerprint check Lake can use.
    Unavailable,
    Off,
    /// The key store holds this library's key.
    On,
}

fn touch_id_of(
    lib: &Library,
    available: bool,
    store: &dyn lake_core::connections::keys::KeyStore,
) -> TouchId {
    use lake_core::vault::kept;
    if !available || !lib.is_protected() {
        return TouchId::Unavailable;
    }
    match lib.vault().ok().flatten().map(|v| kept::kept_in(store, &v)) {
        Some(Ok(Some(_))) => TouchId::On,
        _ => TouchId::Off,
    }
}

/// Why a fingerprint cannot be asked for to open this protected library,
/// where the system has such a check and it cannot be used now.
fn touch_id_why_of(lib: &Library, reader: &Result<(), Option<String>>) -> Option<String> {
    match reader {
        Err(Some(why)) if lib.is_protected() => Some(why.clone()),
        _ => None,
    }
}

/// What a fingerprint is asked for when it opens the library.
const TO_OPEN: &str = "open your library";

/// The key the key store holds for the protected library, once `present`
/// has let the person through (their fingerprint, asked for `what`). The
/// key is not read before that.
fn kept_key(
    lib: &Library,
    store: &dyn lake_core::connections::keys::KeyStore,
    what: &str,
    present: &mut dyn FnMut(&str) -> Result<(), String>,
) -> anyhow::Result<lake_core::vault::Key> {
    use anyhow::Context as _;
    let vault = lib
        .vault()?
        .context("This library is not a protected one.")?;
    present(what).map_err(anyhow::Error::msg)?;
    lake_core::vault::kept::kept_in(store, &vault)?
        .context("Touch ID is not set up for this library on this computer. Type the passphrase.")
}

/// The key of the open protected library, once the person has shown that it
/// is theirs to have: `secret` is its passphrase or its 24 recovery words,
/// and without one a fingerprint is asked for `what`, where one opens this
/// library. That Lake holds the key already is not enough for changing the
/// passphrase or showing the recovery words: the window may be open in
/// front of somebody else.
fn proven_key(
    lib: &Library,
    secret: Option<lake_core::vault::SecretString>,
    store: &dyn lake_core::connections::keys::KeyStore,
    what: &str,
    present: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<lake_core::vault::Key, String> {
    let Some(secret) = secret else {
        return kept_key(lib, store, what, present).map_err(err);
    };
    let vault = lib
        .vault()
        .map_err(err)?
        .ok_or("This library is not a protected one.")?;
    vault.unlock_with(&secret).map_err(not_opened)
}

/// Settings > Library > Change passphrase: `passphrase` opens the library
/// from now on, in place of the one before. `work` is how hard it is made to
/// guess (`vault::PASSPHRASE_WORK`). The recovery words stay as they are.
fn change_passphrase_in(
    lib: &Library,
    current: Option<lake_core::vault::SecretString>,
    passphrase: lake_core::vault::SecretString,
    work: u8,
    store: &dyn lake_core::connections::keys::KeyStore,
    present: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let key = proven_key(
        lib,
        current,
        store,
        "change your library's passphrase",
        present,
    )?;
    lake_core::vault::change_passphrase(&lib.root, &key, passphrase, work).map_err(|e| match e {
        lake_core::vault::VaultError::ShortPassphrase => format!(
            "A passphrase needs at least {} characters.",
            lake_core::vault::SHORTEST_PASSPHRASE
        ),
        e => err(e),
    })
}

/// Settings > Library > Show recovery words: the 24 words that are the
/// library's key, in their order.
fn recovery_words_in(
    lib: &Library,
    secret: Option<lake_core::vault::SecretString>,
    store: &dyn lake_core::connections::keys::KeyStore,
    present: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    use lake_core::vault::ExposeSecret;
    let key = proven_key(
        lib,
        secret,
        store,
        "show your library's recovery words",
        present,
    )?;
    Ok(key
        .recovery_words()
        .expose_secret()
        .split_whitespace()
        .map(str::to_string)
        .collect())
}

/// `current` is the passphrase the library has or its 24 recovery words;
/// `null` asks for a fingerprint instead, where one opens this library.
#[tauri::command]
async fn change_passphrase(
    app: AppHandle,
    current: Option<String>,
    passphrase: String,
) -> CmdResult<()> {
    let current = current.map(lake_core::vault::SecretString::from);
    let passphrase = lake_core::vault::SecretString::from(passphrase);
    on_a_thread(move || {
        let state = app
            .try_state::<AppState>()
            .ok_or("The library is not open.")?;
        change_passphrase_in(
            &state.lib,
            current,
            passphrase,
            lake_core::vault::PASSPHRASE_WORK,
            lake_core::connections::keys::store(),
            &mut presence::check,
        )
    })
    .await
}

/// `secret` as `current` of `change_passphrase`. Answers with the 24 words.
#[tauri::command]
async fn recovery_words(app: AppHandle, secret: Option<String>) -> CmdResult<Vec<String>> {
    let secret = secret.map(lake_core::vault::SecretString::from);
    on_a_thread(move || {
        let state = app
            .try_state::<AppState>()
            .ok_or("The library is not open.")?;
        recovery_words_in(
            &state.lib,
            secret,
            lake_core::connections::keys::store(),
            &mut presence::check,
        )
    })
    .await
}

/// Settings: lets a fingerprint open the library from now on (the key goes
/// into the key store, after one fingerprint), or no longer.
fn set_touch_id_in(
    lib: &Library,
    store: &dyn lake_core::connections::keys::KeyStore,
    on: bool,
    present: &mut dyn FnMut(&str) -> Result<(), String>,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    use lake_core::vault::kept;
    let vault = lib
        .vault()?
        .context("This library is not a protected one.")?;
    if on {
        present("let Touch ID open your library").map_err(anyhow::Error::msg)?;
        kept::keep_in(store, lib)
    } else {
        kept::forget_in(store, &vault)
    }
}

/// Opens the protected library after a fingerprint, as `unlock_library`
/// does after a passphrase.
#[tauri::command]
async fn unlock_with_touch_id(app: AppHandle) -> CmdResult<()> {
    on_a_thread(move || {
        let door = app.state::<Door>();
        let _one = door.trying.lock().unwrap();
        if app.try_state::<AppState>().is_some() {
            return Ok(());
        }
        if door.setup.lock().unwrap().is_some() {
            return Err(NOT_BEFORE_SETUP.into());
        }
        let store = lake_core::connections::keys::store();
        let key = kept_key(&door.lib, store, TO_OPEN, &mut presence::check).map_err(err)?;
        open_and_start(&app, &door, key)
    })
    .await
}

/// Settings > Library > Open with Touch ID. Answers with how it stands now.
#[tauri::command]
async fn set_touch_id(app: AppHandle, on: bool) -> CmdResult<TouchId> {
    on_a_thread(move || {
        let state = app
            .try_state::<AppState>()
            .ok_or("The library is not open.")?;
        let store = lake_core::connections::keys::store();
        set_touch_id_in(&state.lib, store, on, &mut presence::check).map_err(err)?;
        Ok(touch_id_of(&state.lib, presence::reader().is_ok(), store))
    })
    .await
}

fn lock_of(door: &Door) -> LibraryLock {
    let lib = &door.lib;
    let reader = presence::reader();
    let (setting_up, turning_off) = match *door.setup.lock().unwrap() {
        None => (false, None),
        Some(Setup::Off | Setup::Unlocking) if unlocking_unfinished(lib) => {
            (false, Some(TurningOff::Unfinished))
        }
        Some(Setup::Off | Setup::Unlocking) => (false, Some(TurningOff::Asked)),
        Some(_) => (true, None),
    };
    LibraryLock {
        path: lib.root.to_string_lossy().into_owned(),
        protected: lib.is_protected(),
        locked: !lib.is_unlocked(),
        unfinished: protecting_unfinished(lib),
        setting_up,
        turning_off,
        can_protect: !lib.is_protected() && lake_core::index::can_lock(),
        // the key store is asked only where a fingerprint can be
        touch_id: touch_id_of(lib, reader.is_ok(), lake_core::connections::keys::store()),
        touch_id_why: touch_id_why_of(lib, &reader),
    }
}

#[tauri::command]
fn library_lock(door: State<Door>) -> LibraryLock {
    lock_of(&door)
}

/// Why the library cannot be protected right now, as a sentence: it is
/// protected, this build cannot, or Lake is in the middle of something that
/// a restart would cut off.
fn cannot_protect_now(state: &AppState) -> Option<String> {
    if state.lib.is_protected() {
        return Some("This library is protected already.".into());
    }
    if !lake_core::index::can_lock() {
        return Some("This build of Lake cannot protect a library.".into());
    }
    busy_now(state)
}

/// Why its protection cannot be turned off right now, as a sentence.
fn cannot_unprotect_now(state: &AppState) -> Option<String> {
    if !state.lib.is_protected() {
        return Some("This library is not protected.".into());
    }
    busy_now(state)
}

/// What Lake is in the middle of that a restart would cut off, if anything.
fn busy_now(state: &AppState) -> Option<String> {
    if !matches!(*state.recording.lock().unwrap(), RecSlot::Idle) {
        return Some("Stop the recording first.".into());
    }
    if *state.queued.lock().unwrap() > 0 {
        return Some("Lake is still working on your recordings. Try again when it is done.".into());
    }
    None
}

/// Settings > Library > Protect: Lake starts again, and the new start asks
/// for a passphrase before it opens the library (`LibraryLock.setting_up`).
#[tauri::command]
fn begin_protecting(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    if let Some(why) = cannot_protect_now(&state) {
        return Err(why);
    }
    std::env::set_var(SETUP_ENV, SETUP_PROTECT);
    app.restart()
}

/// The 24 recovery words of the key just made, and which of them are asked
/// back (counted from 0).
#[derive(Serialize, Debug)]
pub struct RecoveryWords {
    words: Vec<String>,
    ask: Vec<usize>,
}

/// Takes the passphrase the person chose and makes the library's key.
/// Nothing is written: the key waits in the door for `protect_now`. `work`
/// is how hard the passphrase is made to guess (`vault::PASSPHRASE_WORK`). Asked
/// again, it makes another key with other words.
fn prepare_protecting_with(
    door: &Door,
    passphrase: lake_core::vault::SecretString,
    work: u8,
) -> anyhow::Result<RecoveryWords> {
    use lake_core::vault::{ExposeSecret, Key, Vault, SHORTEST_PASSPHRASE};
    let mut setup = door.setup.lock().unwrap();
    if !matches!(*setup, Some(Setup::Asked | Setup::Ready(_))) {
        anyhow::bail!("Lake was not asked to protect this library.");
    }
    if passphrase.expose_secret().chars().count() < SHORTEST_PASSPHRASE {
        anyhow::bail!("A passphrase needs at least {SHORTEST_PASSPHRASE} characters.");
    }
    let key = Key::generate();
    let mut vault = Vault::new(&key);
    vault.set_passphrase_at(&key, passphrase, work)?;
    let words: Vec<String> = key
        .recovery_words()
        .expose_secret()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let ask = lake_core::vault::asked_back(words.len());
    *setup = Some(Setup::Ready(Box::new(Prepared {
        key,
        vault,
        ask: ask.clone(),
    })));
    Ok(RecoveryWords { words, ask })
}

/// Locks the library with the key `prepare_protecting` made, once `typed`
/// are the words that were asked back, in their order. With other words
/// nothing is written and they can be typed again. The library is unlocked
/// when this returns. `playback` is the folder of the player's copies,
/// which go.
fn protect_now(
    door: &Door,
    typed: &[String],
    playback: Option<&Path>,
    progress: &mut dyn FnMut(&lake_core::vault::switch::Step) -> bool,
) -> anyhow::Result<lake_core::vault::switch::Report> {
    use anyhow::Context as _;
    use lake_core::vault::ExposeSecret;
    let (key, vault) = {
        let mut setup = door.setup.lock().unwrap();
        let Some(Setup::Ready(prepared)) = &*setup else {
            anyhow::bail!("Choose a passphrase first.");
        };
        let words = prepared.key.recovery_words();
        let words: Vec<&str> = words.expose_secret().split_whitespace().collect();
        let right = typed.len() == prepared.ask.len()
            && prepared
                .ask
                .iter()
                .zip(typed)
                .all(|(n, word)| word.trim().eq_ignore_ascii_case(words[*n]));
        if !right {
            anyhow::bail!(
                "Those are not the words Lake asked for. Nothing was changed: check the \
                 paper and type them again."
            );
        }
        let Some(Setup::Ready(prepared)) = setup.replace(Setup::Locking) else {
            unreachable!("it was ready a moment ago, under the same lock");
        };
        let Prepared { key, vault, .. } = *prepared;
        (key, vault)
    };
    let report = lake_core::vault::switch::turn_on_from(&door.lib, &key, vault, playback, progress)
        .context(
            "Protecting stopped. Nothing is lost: quit Lake and open it again, and it goes on \
             where it stopped once the passphrase is typed",
        )?;
    door.lib.unlock(key)?;
    *door.setup.lock().unwrap() = None;
    Ok(report)
}

/// Runs `work` on a thread of its own and waits for it without holding up
/// the async runtime. What `start` starts must not be started from inside
/// that runtime (see `unlock_library`).
async fn on_a_thread<T: Send + 'static>(
    work: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    // the thread ended without an answer: it panicked
    result
        .await
        .unwrap_or_else(|_| Err("Lake could not finish that.".into()))
}

/// The passphrase for the library that is about to be protected. Answers
/// with the recovery words to show; making the key's passphrase entry
/// takes about a second.
#[tauri::command]
async fn prepare_protecting(app: AppHandle, passphrase: String) -> CmdResult<RecoveryWords> {
    let passphrase = lake_core::vault::SecretString::from(passphrase);
    on_a_thread(move || {
        let work = lake_core::vault::PASSPHRASE_WORK;
        prepare_protecting_with(&app.state::<Door>(), passphrase, work).map_err(err)
    })
    .await
}

/// What `protect_library` answers with when the library is protected.
#[derive(Serialize, Debug)]
pub struct Protected {
    /// Files locked.
    files: usize,
    bytes: u64,
    /// Files left as they are (links, files locked with another key).
    left: usize,
}

/// How often the window hears how far the locking is, at most.
const PROTECTING_TICK: std::time::Duration = std::time::Duration::from_millis(100);

/// `words` are the recovery words that were asked back. Locks every file
/// (`lake://protecting` says how far it is), then opens the library as
/// `unlock_library` does.
#[tauri::command]
async fn protect_library(app: AppHandle, words: Vec<String>) -> CmdResult<Protected> {
    on_a_thread(move || {
        let door = app.state::<Door>();
        let playback = lake_core::trash::playback_cache();
        let mut told = std::time::Instant::now() - PROTECTING_TICK;
        let report = protect_now(&door, &words, playback.as_deref(), &mut |step| {
            if step.done == step.of || told.elapsed() >= PROTECTING_TICK {
                told = std::time::Instant::now();
                let _ = app.emit("lake://protecting", (step.done, step.of));
            }
            true
        })
        .map_err(err)?;
        start(&app, &door.lib).map_err(err)?;
        Ok(Protected {
            files: report.changed,
            bytes: report.bytes,
            left: report.left.len(),
        })
    })
    .await
}

/// Calls protecting off, or turning protection off, before anything was
/// written.
fn cancel_setup(door: &Door) -> anyhow::Result<()> {
    let mut setup = door.setup.lock().unwrap();
    match *setup {
        Some(Setup::Locking) => anyhow::bail!("The library is being protected."),
        Some(Setup::Unlocking) => anyhow::bail!("The library is being unlocked."),
        Some(Setup::Off) if unlocking_unfinished(&door.lib) => anyhow::bail!(
            "Turning protection off was started and has to be finished before the library opens."
        ),
        _ => *setup = None,
    }
    Ok(())
}

/// Settings > Library > Protect, switched off: Lake starts again, and the
/// new start asks for the passphrase before it unlocks the files
/// (`LibraryLock.turning_off`).
#[tauri::command]
fn begin_unprotecting(app: AppHandle, state: State<AppState>) -> CmdResult<()> {
    if let Some(why) = cannot_unprotect_now(&state) {
        return Err(why);
    }
    std::env::set_var(SETUP_ENV, SETUP_UNPROTECT);
    app.restart()
}

/// Makes the protected library a plain one again with its key, as `lake
/// unprotect` does: every file unlocked, then the index, and the copy of
/// the key that a fingerprint opened leaves the key store. Stopped by an
/// error, it can be asked again and goes on where it stopped.
fn unprotect_now(
    door: &Door,
    key: &lake_core::vault::Key,
    store: &dyn lake_core::connections::keys::KeyStore,
    progress: &mut dyn FnMut(&lake_core::vault::switch::Step) -> bool,
) -> anyhow::Result<lake_core::vault::switch::Report> {
    use anyhow::Context as _;
    let vault = door
        .lib
        .vault()?
        .context("This library is not a protected one.")?;
    {
        let mut setup = door.setup.lock().unwrap();
        if !matches!(*setup, Some(Setup::Off)) {
            anyhow::bail!("Lake was not asked to turn this library's protection off.");
        }
        *setup = Some(Setup::Unlocking);
    }
    let report = lake_core::vault::switch::turn_off(&door.lib, key, progress)
        .inspect_err(|_| *door.setup.lock().unwrap() = Some(Setup::Off))
        .context(
            "Turning protection off stopped. Nothing is lost: what is unlocked stays \
             unlocked, and trying again goes on where it stopped",
        )?;
    // that key opens nothing any more
    if let Err(e) = lake_core::vault::kept::forget_in(store, &vault) {
        tracing::warn!("the library's key stays in the key store: {e:#}");
    }
    *door.setup.lock().unwrap() = None;
    Ok(report)
}

/// What `unprotect_library` answers with when the library is plain again.
#[derive(Serialize, Debug)]
pub struct Unprotected {
    /// Files unlocked.
    files: usize,
    bytes: u64,
    /// Files left as they are (links, files locked with another key).
    left: usize,
}

/// Unlocks every file with the key `opened` gives (`lake://unprotecting`
/// says how far it is), then starts the library as the plain one it is.
fn unprotect_and_start(
    app: &AppHandle,
    opened: impl FnOnce(&Door) -> CmdResult<lake_core::vault::Key>,
) -> CmdResult<Unprotected> {
    let door = app.state::<Door>();
    let _one = door.trying.lock().unwrap();
    if app.try_state::<AppState>().is_some() {
        return Err("The library is open already.".into());
    }
    let key = opened(&door)?;
    let mut told = std::time::Instant::now() - PROTECTING_TICK;
    let store = lake_core::connections::keys::store();
    let report = unprotect_now(&door, &key, store, &mut |step| {
        if step.done == step.of || told.elapsed() >= PROTECTING_TICK {
            told = std::time::Instant::now();
            let _ = app.emit("lake://unprotecting", (step.done, step.of));
        }
        true
    })
    .map_err(err)?;
    start(app, &door.lib).map_err(err)?;
    Ok(Unprotected {
        files: report.changed,
        bytes: report.bytes,
        left: report.left.len(),
    })
}

/// `secret` is the passphrase of the protected library, or its 24 recovery
/// words: with it the library is made a plain one again and opened.
#[tauri::command]
async fn unprotect_library(app: AppHandle, secret: String) -> CmdResult<Unprotected> {
    let secret = lake_core::vault::SecretString::from(secret);
    on_a_thread(move || {
        unprotect_and_start(&app, |door| {
            let vault = door
                .lib
                .vault()
                .map_err(err)?
                .ok_or("This library is not a protected one.")?;
            vault.unlock_with(&secret).map_err(not_opened)
        })
    })
    .await
}

/// `unprotect_library` after a fingerprint, where one opens this library.
#[tauri::command]
async fn unprotect_with_touch_id(app: AppHandle) -> CmdResult<Unprotected> {
    on_a_thread(move || {
        unprotect_and_start(&app, |door| {
            let store = lake_core::connections::keys::store();
            kept_key(
                &door.lib,
                store,
                "turn off your library's protection",
                &mut presence::check,
            )
            .map_err(err)
        })
    })
    .await
}

/// The person changed their mind before anything was unlocked: the library
/// stays protected, and the window asks for its passphrase to open it.
#[tauri::command]
fn cancel_unprotecting(door: State<Door>) -> CmdResult<()> {
    // held while the files are unlocked, which is past calling off
    let Ok(_one) = door.trying.try_lock() else {
        return Err("The library is being unlocked.".into());
    };
    cancel_setup(&door).map_err(err)
}

/// The person changed their mind before anything was locked: the library
/// opens as the plain one it is.
#[tauri::command]
async fn cancel_protecting(app: AppHandle) -> CmdResult<()> {
    on_a_thread(move || {
        let door = app.state::<Door>();
        let _one = door.trying.lock().unwrap();
        if app.try_state::<AppState>().is_some() {
            return Ok(());
        }
        cancel_setup(&door).map_err(err)?;
        start(&app, &door.lib).map_err(err)
    })
    .await
}

/// The key of a protected library, from what was typed: its passphrase, or
/// its 24 recovery words.
fn typed_key(
    lib: &Library,
    typed: &lake_core::vault::SecretString,
) -> anyhow::Result<lake_core::vault::Key> {
    let vault = lib
        .vault()?
        .ok_or_else(|| anyhow::anyhow!("This library is not a protected one."))?;
    Ok(vault.unlock_with(typed)?)
}

/// Whether the locking of this library's files was started and not finished
/// (`vault::switch::turn_on`): it goes on once the library is opened.
fn protecting_unfinished(lib: &Library) -> bool {
    use lake_core::vault::switch::TURNING_ON;
    let state = lib.vault().ok().flatten().and_then(|v| v.state);
    state.as_deref() == Some(TURNING_ON)
}

/// Opens a protected library with its key. One whose protecting was cut off
/// is finished first, as `lake protect` does: the files that are still plain
/// are locked (`progress` after each), then the index. `playback` is the
/// folder of the player's copies, which go.
fn open_with(
    lib: &Library,
    key: lake_core::vault::Key,
    playback: Option<&Path>,
    progress: &mut dyn FnMut(&lake_core::vault::switch::Step) -> bool,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    if protecting_unfinished(lib) {
        let vault = lib
            .vault()?
            .context("This library is not a protected one.")?;
        lake_core::vault::switch::turn_on_from(lib, &key, vault, playback, progress)
            // the locking holds the key while it works; a library that
            // did not open keeps none
            .inspect_err(|_| lib.lock())
            .context(
                "Protecting stopped. Nothing is lost: what is locked stays locked, and \
                 trying again goes on where it stopped",
            )?;
    }
    lib.unlock(key)
}

/// Opens the protected library with its key (`open_with`; `lake://protecting`
/// says how far the locking is, where there is some left to do), and starts
/// everything a plain library has from the start.
fn open_and_start(app: &AppHandle, door: &Door, key: lake_core::vault::Key) -> CmdResult<()> {
    let playback = lake_core::trash::playback_cache();
    let mut told = std::time::Instant::now() - PROTECTING_TICK;
    open_with(&door.lib, key, playback.as_deref(), &mut |step| {
        if step.done == step.of || told.elapsed() >= PROTECTING_TICK {
            told = std::time::Instant::now();
            let _ = app.emit("lake://protecting", (step.done, step.of));
        }
        true
    })
    .map_err(err)?;
    start(app, &door.lib).map_err(|e| {
        door.lib.lock();
        err(e)
    })
}

/// Why the library is not opened while it waits to be protected or to be
/// made plain again.
const NOT_BEFORE_SETUP: &str = "Lake was asked to change this library's protection first.";

/// Why what was typed did not open the library, as a sentence.
fn not_opened(e: impl Into<anyhow::Error>) -> String {
    use lake_core::vault::VaultError;
    let e = e.into();
    match e.downcast_ref::<VaultError>() {
        Some(VaultError::WrongPassphrase) => {
            "That does not open this library. Check the passphrase, or type the 24 \
             recovery words."
                .into()
        }
        Some(VaultError::NoPassphrase) => {
            "This library has no passphrase. Its 24 recovery words open it.".into()
        }
        _ => err(e),
    }
}

/// Opens the protected library with what was typed, and starts everything a
/// plain library has from the start.
fn unlock_and_start(app: &AppHandle, secret: lake_core::vault::SecretString) -> CmdResult<()> {
    let door = app.state::<Door>();
    let _one = door.trying.lock().unwrap();
    if app.try_state::<AppState>().is_some() {
        return Ok(());
    }
    if door.setup.lock().unwrap().is_some() {
        return Err(NOT_BEFORE_SETUP.into());
    }
    let key = typed_key(&door.lib, &secret).map_err(not_opened)?;
    open_and_start(app, &door, key)
}

/// `secret` is the passphrase of the protected library, or its 24 recovery
/// words. A library whose protecting was cut off is finished with it first
/// (`LibraryLock.unfinished`). The work is done on a thread of its own: checking a passphrase
/// takes about a second by design, and what `start` starts must not be
/// started from inside the async runtime (the connections' network client
/// is a blocking one, which panics there).
#[tauri::command]
async fn unlock_library(app: AppHandle, secret: String) -> CmdResult<()> {
    let secret = lake_core::vault::SecretString::from(secret);
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(unlock_and_start(&app, secret));
    });
    // the thread ended without an answer: it panicked
    result
        .await
        .unwrap_or_else(|_| Err("Lake could not open the library.".into()))
}

/// What the app keeps of a library while it runs, and the work its last run
/// left: memories not finished, Droplet clips copied but not yet in the
/// library. A protected library gets here only unlocked: its index does not
/// open without the key.
fn open_state(lib: &Library) -> anyhow::Result<(AppState, Receiver<Job>)> {
    let index = Index::open(lib)?;
    let (tx, rx) = channel::<Job>();
    let leftover = startup_jobs(lib, &index);
    let queued = Arc::new(Mutex::new(leftover.len()));
    for j in leftover {
        let _ = tx.send(j);
    }
    let state = AppState {
        lib: lib.clone(),
        last_search: Mutex::new(None),
        searches: std::sync::atomic::AtomicU64::new(0),
        index: Mutex::new(index),
        jobs: tx,
        queued,
        status: Arc::new(Mutex::new(Status::Ready)),
        recording: Arc::new(Mutex::new(RecSlot::Idle)),
        primed: Arc::new(Mutex::new(None)),
        pulling: Arc::new(Mutex::new(std::collections::HashSet::new())),
        inflight: Inflight::default(),
        router: RouterSlot::default(),
        playing: Mutex::new(None),
    };
    Ok((state, rx))
}

/// Starts everything that reads or writes the library: at launch for a
/// plain one, once it is unlocked for a protected one.
fn start(app: &AppHandle, lib: &Library) -> anyhow::Result<()> {
    let (state, rx) = open_state(lib)?;
    let (queued, status) = (state.queued.clone(), state.status.clone());
    let (inflight, router) = (state.inflight.clone(), state.router.clone());
    {
        // takes a crash left in a protected library's inbox come in
        let (lib, jobs, queued) = (lib.clone(), state.jobs.clone(), state.queued.clone());
        std::thread::spawn(move || {
            for take in leftover_takes(&lib, TAKE_AT_REST) {
                *queued.lock().unwrap() += 1;
                let _ = jobs.send(Job::ImportOwned(take));
            }
        });
    }
    {
        let slot = state.router.clone();
        std::thread::spawn(move || router_idler(slot));
    }
    prime_input(&state.primed);
    app.manage(state);
    {
        let (handle, lib) = (app.clone(), lib.clone());
        std::thread::spawn(move || worker(handle, lib, rx, queued, status, inflight, router));
    }
    device::watch(app.clone());
    // the window plays audio from the library and from the player's
    // copies, and can load no other file
    let played = [
        lib.root.clone(),
        app.path().app_cache_dir()?.join("playback"),
    ];
    allow_assets(app, &played)?;
    #[cfg(target_os = "linux")]
    if let Some(media) = app.try_state::<media_server::MediaServer>() {
        media.allow(&played);
        // a protected library's recordings are no files: the server asks
        // for them here, as the audio protocol does elsewhere
        if lib.is_protected() {
            let app = app.clone();
            media.serve_memories(move |id| held_audio(&app, id));
        }
    }
    let lib2 = lib.clone();
    std::thread::spawn(move || tend_clips(&lib2));
    // memories deleted thirty days ago or more go for good
    let lib3 = lib.clone();
    std::thread::spawn(move || {
        if let Err(e) = lake_core::trash::sweep(&lib3) {
            tracing::warn!("emptying the trash: {e:#}");
        }
    });
    // connections reach the network through one client, and steps
    // that take minutes (asking Claude) run on a thread of their
    // own with their own index, so nothing in the app waits on them
    lake_ml::net::carry_connections();
    let (wake, woken) = std::sync::mpsc::channel::<()>();
    let waker = std::sync::Mutex::new(wake.clone());
    lake_core::rules::queue::put_off(move || {
        let _ = waker.lock().map(|w| w.send(()));
    });
    let app3 = app.clone();
    std::thread::spawn(move || {
        let lib = app3.state::<AppState>().lib.clone();
        while woken.recv().is_ok() {
            while woken.try_recv().is_ok() {}
            let worked = lake_core::Index::open(&lib)
                .and_then(|index| lake_core::rules::work(&lib, &index))
                .inspect_err(|e| tracing::warn!("rules: {e:#}"))
                .unwrap_or_default();
            for id in worked {
                let _ = app3.emit("lake://memory-updated", &id);
            }
        }
    });
    // what the last quit left queued
    let _ = wake.send(());
    // events the rules have not heard yet, from `lake` or a run cut short
    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<AppState>();
        let fired = state.index.lock().is_ok_and(|i| {
            let fired = lake_core::rules::settle(&state.lib, &i);
            // and runs of rules with steps that the last quit cut short
            let resumed = lake_core::rules::resume(&state.lib, &i)
                .inspect_err(|e| tracing::warn!("rules: {e:#}"))
                .unwrap_or(0);
            fired || resumed > 0
        });
        if fired {
            let _ = app2.emit("lake://memory-updated", "");
        }
    });
    Ok(())
}

/// Lake cannot start and there is no window to say so in: the reason goes
/// into a message box of its own, and Lake quits when it is closed.
fn say_and_quit(mut context: tauri::Context, message: String) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
    tracing::error!("{message}");
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            // off the main thread: the box blocks until it is closed
            std::thread::spawn(move || {
                handle
                    .dialog()
                    .message(message)
                    .title("Lake")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
                handle.exit(1);
            });
            Ok(())
        })
        .build(context)
        .expect("error while building Lake")
        .run(|_, _| {});
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("lake=info".parse().unwrap()),
        )
        .try_init();
    let context = tauri::generate_context!();
    let root = Library::default_root();
    let lib = match Library::open_or_create(&root) {
        Ok(lib) => lib,
        Err(e)
            if e.is::<lake_core::library::NewerLibrary>()
                || e.is::<lake_core::library::MissingVault>() =>
        {
            return say_and_quit(context, e.to_string())
        }
        Err(e) => panic!("create the library folder: {e:#}"),
    };
    // asked for in Settings just before this start; no later start inherits it
    let setup = setup_of(&lib, std::env::var(SETUP_ENV).ok().as_deref());
    let setting_up = setup.is_some();
    std::env::remove_var(SETUP_ENV);
    // partial model downloads left by a quit or a crash (on a thread: it walks the disk)
    {
        let models_dir = lib.models_dir();
        std::thread::spawn(move || {
            if let Ok(mm) = ModelManager::new(models_dir) {
                mm.sweep_partials();
            }
        });
    }
    let builder = tauri::Builder::default();
    // Linux: the player's audio comes from a server of Lake's own
    #[cfg(target_os = "linux")]
    let media = media_server::MediaServer::start_retrying()
        .inspect_err(|e| tracing::warn!("audio will not play: {e}"))
        .ok();
    #[cfg(target_os = "linux")]
    let builder = match &media {
        Some(media) => builder.plugin(media.plugin()),
        None => builder,
    };
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // the key compiled in (LAKE_UPDATER_PUBKEY) is the one every update must match
        .plugin(
            tauri_plugin_updater::Builder::new()
                .pubkey(updates::PUBKEY)
                .build(),
        )
        // a protected library's audio, from memory; on a thread, because a
        // long recording takes seconds to unlock and decode
        .register_asynchronous_uri_scheme_protocol(AUDIO_SCHEME, |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            std::thread::spawn(move || responder.respond(answer_audio(&app, &request)));
        })
        .manage(Door {
            lib: lib.clone(),
            trying: Mutex::new(()),
            setup: Mutex::new(setup),
        })
        .manage(device::DeviceSlot::default())
        .manage(device::SyncState::default())
        .setup(move |app| {
            let version = app.package_info().version.clone();
            let updates = Updates::new(app.path().app_config_dir()?, version);
            updates.spawn_scheduler(app.handle().clone());
            app.manage(updates);
            std::thread::spawn(login_item::refresh);
            // Linux: the web view asks the audio server directly, and the
            // server sends what a started library allows it (`start`)
            #[cfg(target_os = "linux")]
            if let Some(media) = media {
                media_server::bypass_proxy_in(app);
                app.manage(media);
            }
            // a protected library starts when it is unlocked (`unlock_library`),
            // one whose protection is to change when that is done or called off
            if lib.is_unlocked() && !setting_up {
                start(app.handle(), &lib)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            library_lock,
            unlock_library,
            unlock_with_touch_id,
            set_touch_id,
            begin_protecting,
            prepare_protecting,
            protect_library,
            cancel_protecting,
            begin_unprotecting,
            unprotect_library,
            change_passphrase,
            recovery_words,
            unprotect_with_touch_id,
            cancel_unprotecting,
            library_info,
            list_memories,
            get_memory,
            playback_audio,
            import_paths,
            start_recording,
            stop_recording,
            prime_recording,
            recording_state,
            resume_memory,
            search,
            note_search,
            trash_count,
            empty_trash,
            searches_kept,
            clear_searches,
            set_label,
            warm_router,
            set_title,
            set_done,
            name_speaker,
            known_voices,
            rename_voice,
            forget_voice,
            delete_memory,
            models_status,
            pull_model,
            get_config,
            list_rules,
            set_rule_on,
            add_label,
            remove_label,
            save_rule,
            delete_rule,
            rule_activity,
            undo_rule,
            step_values,
            set_step_value,
            answer_step,
            list_plugins,
            try_rule,
            list_prompts,
            save_prompt,
            remove_prompt,
            list_connections,
            test_connection,
            connection_choices,
            connect,
            disconnect,
            open_key_page,
            set_config,
            export_all,
            reindex,
            reveal,
            update_info,
            update_check,
            update_download,
            update_set_prefs,
            update_restart,
            login_item,
            set_login_item,
            device::device_state,
            device::device_set_gestures,
            device::device_set_preroll,
            device::device_sync,
            device::device_release,
            device::device_present
        ])
        .build(context)
        .expect("error while building Lake")
        .run(|app, event| {
            // a downloaded update goes in as Lake quits, so the next launch is the new version
            if let tauri::RunEvent::Exit = event {
                if let Some(updates) = app.try_state::<Arc<Updates>>() {
                    updates.install_on_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_given_no_file_access_by_its_configuration() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let allow = conf
            .pointer("/app/security/assetProtocol/scope/allow")
            .and_then(|a| a.as_array())
            .expect("an allow list");
        assert!(allow.is_empty(), "folders are allowed at start: {allow:?}");
        let caps: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let granted: Vec<&str> = caps["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        // opening a path or an address is the backend's to do, never the window's
        assert!(
            !granted.iter().any(|p| p.starts_with("opener:")),
            "{granted:?}"
        );
    }

    /// On Linux the player's audio comes from Lake's own server
    /// (docs/UI-API.md). The Linux rules replace the common ones whole, so
    /// they must stay the common ones plus exactly that.
    #[test]
    fn linux_content_rules_add_only_what_playing_from_the_media_server_needs() {
        fn rules(conf: &str) -> std::collections::BTreeMap<String, Vec<String>> {
            let conf: serde_json::Value = serde_json::from_str(conf).unwrap();
            let csp = conf
                .pointer("/app/security/csp")
                .and_then(|c| c.as_str())
                .expect("a content-security policy");
            csp.split(';')
                .map(|rule| {
                    let mut words = rule.split_whitespace().map(str::to_string);
                    (words.next().expect("a directive"), words.collect())
                })
                .collect()
        }
        let mut expected = rules(include_str!("../tauri.conf.json"));
        expected
            .get_mut("media-src")
            .expect("media-src")
            .push("http://127.0.0.1:*".into());
        assert_eq!(rules(include_str!("../tauri.linux.conf.json")), expected);
    }

    // Tauri's stand-in app is not built into the tests on Windows (Cargo.toml)
    #[cfg(not(windows))]
    #[test]
    fn the_window_loads_files_from_the_folders_it_is_given_and_no_others() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lake");
        let cache = tmp.path().join("cache").join("playback");
        let other = tmp.path().join("Documents");
        let memory = lib.join("memories").join("2026").join(".kept").join("m");
        for d in [&memory, &cache, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let files = [
            memory.join("source.wav"),
            cache.join("01ABC.wav"),
            other.join("taxes.pdf"),
        ];
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        // as tauri.conf.json has it: nothing allowed, folders whose name
        // starts with a dot matched like any other
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().app.security.asset_protocol.scope =
            tauri::utils::config::FsScope::Scope {
                allow: Vec::new(),
                deny: Vec::new(),
                require_literal_leading_dot: Some(false),
            };
        let app = tauri::test::mock_builder().build(context).unwrap();
        let scope = app.asset_protocol_scope();
        assert!(files.iter().all(|f| !scope.is_allowed(f)));
        allow_assets(app.handle(), &[lib.clone(), cache.clone()]).unwrap();
        assert!(scope.is_allowed(&files[0]));
        assert!(scope.is_allowed(&files[1]));
        assert!(!scope.is_allowed(&files[2]));
        assert!(!scope.is_allowed(lib.join("..").join("Documents").join("taxes.pdf")));
        // a link out of the library leads nowhere
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, lib.join("out")).unwrap();
            assert!(!scope.is_allowed(lib.join("out").join("taxes.pdf")));
        }
    }

    /// 1.5 s of a tone, as a WAV file.
    fn wav() -> Vec<u8> {
        let pcm: Vec<u8> = (0..24_000)
            .flat_map(|i| (((i as f32 * 0.17).sin() * 9000.0) as i16).to_le_bytes())
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&16_000u32.to_le_bytes());
        out.extend_from_slice(&32_000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        out.extend_from_slice(&pcm);
        out
    }

    /// Every file under `dir` with what it holds.
    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    fn door(lib: &Library, setup: Option<Setup>) -> Door {
        Door {
            lib: lib.clone(),
            trying: Mutex::new(()),
            setup: Mutex::new(setup),
        }
    }

    /// A library holding one recording that is not transcribed yet, then
    /// protected with a passphrase, as a new start of Lake finds it: locked.
    /// What `unlock_library` does with what was typed, short of starting
    /// the library.
    fn unlock(lib: &Library, typed: lake_core::vault::SecretString) -> anyhow::Result<()> {
        open_with(lib, typed_key(lib, &typed)?, None, &mut |_| true)
    }

    /// What `unlock_with_touch_id` does, short of starting the library.
    fn unlock_with_kept_key(
        lib: &Library,
        store: &dyn lake_core::connections::keys::KeyStore,
        present: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> anyhow::Result<()> {
        open_with(
            lib,
            kept_key(lib, store, TO_OPEN, present)?,
            None,
            &mut |_| true,
        )
    }

    fn protected(tmp: &Path, passphrase: &str) -> (Library, lake_core::vault::Key) {
        use lake_core::vault::{switch, Key, Vault};
        let lib = Library::open_or_create(tmp.join("Lake")).unwrap();
        let take = tmp.join("take.wav");
        std::fs::write(&take, wav()).unwrap();
        {
            let index = Index::open(&lib).unwrap();
            lake_core::pipeline::ingest(&lib, &index, &take, &mut |_| {}).unwrap();
        }
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        // quick to check, for a test; Lake's own costs a second a try
        vault.set_passphrase_at(&key, passphrase.into(), 4).unwrap();
        switch::turn_on_from(&lib, &key, vault, None, &mut |_| true).unwrap();
        lib.lock();
        (lib, key)
    }

    #[test]
    fn a_plain_library_is_open_from_the_start() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let lock = lock_of(&door(&lib, None));
        assert!(!lock.protected && !lock.locked, "{lock:?}");
        assert!(!protecting_unfinished(&lib));
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().count().unwrap(), 0);
        // and it has nothing to unlock
        assert!(unlock(&lib, "anything".into()).is_err());
        // the player is given the recording
        let take = tmp.path().join("take.wav");
        std::fs::write(&take, wav()).unwrap();
        let index = state.index.lock().unwrap();
        let dir = lake_core::pipeline::ingest(&lib, &index, &take, &mut |_| {})
            .unwrap()
            .dir;
        let memory = Library::read_memory(&dir).unwrap();
        let file = audio_for_window(&lib, &dir, &memory).expect("audio");
        assert!(Path::new(&file).starts_with(&dir), "{file}");
    }

    #[test]
    fn a_protected_library_opens_in_the_app_with_its_passphrase_and_not_without() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _key) = protected(tmp.path(), "correct horse battery");
        let lock = lock_of(&door(&lib, None));
        assert!(lock.protected && lock.locked, "{lock:?}");
        assert!(!protecting_unfinished(&lib));

        // locked, and after a wrong passphrase: nothing opens, nothing changes
        let before = files(&lib.root);
        assert!(open_state(&lib).is_err());
        let wrong = unlock(&lib, "correct horse batterx".into()).unwrap_err();
        assert!(wrong.to_string().contains("does not open"), "{wrong}");
        assert!(lock_of(&door(&lib, None)).locked);
        assert!(open_state(&lib).is_err());
        assert_eq!(files(&lib.root), before);

        unlock(&lib, "correct horse battery".into()).unwrap();
        assert!(!lock_of(&door(&lib, None)).locked && lock_of(&door(&lib, None)).protected);
        let (state, jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().count().unwrap(), 1);
        // the recording waiting for its transcript is picked up, as at any start
        assert!(matches!(jobs.try_recv(), Ok(Job::Resume(_))));
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn a_protected_library_opens_in_the_app_with_its_recovery_words() {
        use lake_core::vault::ExposeSecret;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path(), "correct horse battery");
        let other = lake_core::vault::Key::generate().recovery_words();
        assert!(unlock(&lib, other.expose_secret().into()).is_err());
        assert!(lock_of(&door(&lib, None)).locked);
        unlock(&lib, key.recovery_words().expose_secret().into()).unwrap();
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().count().unwrap(), 1);
    }

    #[test]
    fn a_protected_recording_is_played_from_memory_and_no_copy_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _key) = protected(tmp.path(), "correct horse battery");
        // a second recording, compressed: a Droplet clip is FLAC
        unlock(&lib, "correct horse battery".into()).unwrap();
        let (state, _jobs) = open_state(&lib).unwrap();
        let tone: Vec<i16> = (0..8000).map(|i| ((i % 100) * 200) as i16).collect();
        let clip = tmp.path().join("clip.flac");
        let flac = lake_audio::droplet::flac_bytes(16_000, &[tone.clone(), tone]).unwrap();
        std::fs::write(&clip, &flac).unwrap();
        let clip_dir = {
            let index = state.index.lock().unwrap();
            lake_core::pipeline::ingest(&lib, &index, &clip, &mut |_| {})
                .unwrap()
                .dir
        };
        let ids: Vec<(String, PathBuf)> = {
            let index = state.index.lock().unwrap();
            let list = index.list(10).unwrap();
            list.iter()
                .map(|m| (m.id.clone(), lib.find_dir(&m.id).unwrap()))
                .collect()
        };
        assert_eq!(ids.len(), 2);
        let (take_id, take_dir) = ids.iter().find(|(_, d)| *d != clip_dir).unwrap();
        let (clip_id, _) = ids.iter().find(|(_, d)| *d == clip_dir).unwrap();

        // the window is given a name to ask by, not a file
        let memory = Library::read_memory(take_dir).unwrap();
        assert_eq!(
            audio_for_window(&lib, take_dir, &memory),
            Some(format!("memory:{take_id}"))
        );

        let before = files(tmp.path());
        // a WAV recording is played as it was imported, byte for byte
        let take = playing(&state, take_id).unwrap();
        assert!(*take == wav());
        // asked again (the player asks in parts): the same bytes, not a second copy
        assert!(Arc::ptr_eq(&take, &playing(&state, take_id).unwrap()));
        // a compressed one is played as the WAV a plain library's player gets
        let played = playing(&state, clip_id).unwrap();
        let plain = lake_audio::playback::wav_bytes(
            &lake_audio::decode_source(Box::new(std::io::Cursor::new(flac)), &clip).unwrap(),
        )
        .unwrap();
        assert!(*played == plain && played.starts_with(b"RIFF"));
        // only one recording is held
        assert!(!Arc::ptr_eq(&take, &playing(&state, take_id).unwrap()));
        // nothing was written for any of it, in the library or beside it
        assert_eq!(files(tmp.path()), before);

        // what is not a memory's id is not looked for
        for id in ["", "nope", "../take", "a/b"] {
            assert!(playing(&state, id).is_err(), "{id:?}");
        }
        // and while the library is locked nothing is played
        lib.lock();
        *state.playing.lock().unwrap() = None;
        assert!(playing(&state, take_id).is_err());
    }

    #[test]
    fn the_player_is_answered_in_the_parts_it_asks_for() {
        use tauri::http::{header, StatusCode};
        let wav: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let head = |r: &tauri::http::Response<Vec<u8>>, name: header::HeaderName| {
            r.headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_string())
        };

        // no range: all of it
        let all = audio_response(&wav, None);
        assert_eq!(all.status(), StatusCode::OK);
        assert!(*all.body() == wav);
        assert_eq!(
            head(&all, header::CONTENT_TYPE).as_deref(),
            Some("audio/wav")
        );
        assert_eq!(head(&all, header::ACCEPT_RANGES).as_deref(), Some("bytes"));

        // a part, first and last byte included
        let part = audio_response(&wav, Some("bytes=100-299"));
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert!(part.body()[..] == wav[100..300]);
        assert_eq!(
            head(&part, header::CONTENT_RANGE).as_deref(),
            Some("bytes 100-299/3000000")
        );
        assert_eq!(head(&part, header::CONTENT_LENGTH).as_deref(), Some("200"));

        // "from here on" is answered with one part, and says where it ends
        let open = audio_response(&wav, Some("bytes=2000-"));
        assert_eq!(open.body().len() as u64, AUDIO_PART);
        assert_eq!(
            head(&open, header::CONTENT_RANGE),
            Some(format!("bytes 2000-{}/3000000", 2000 + AUDIO_PART - 1))
        );
        // the end of the file, asked for three ways
        for range in ["bytes=2999990-", "bytes=-10", "bytes=2999990-9999999"] {
            let tail = audio_response(&wav, Some(range));
            assert!(tail.body()[..] == wav[2_999_990..], "{range}");
            assert_eq!(
                head(&tail, header::CONTENT_RANGE).as_deref(),
                Some("bytes 2999990-2999999/3000000"),
                "{range}"
            );
        }

        // past the end, backwards, or not a range of bytes
        for range in [
            "bytes=3000000-",
            "bytes=5-2",
            "bytes=-0",
            "seconds=1-2",
            "bytes=a-b",
            "",
        ] {
            let none = audio_response(&wav, Some(range));
            assert_eq!(none.status(), StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
            assert!(none.body().is_empty());
            assert_eq!(
                head(&none, header::CONTENT_RANGE).as_deref(),
                Some("bytes */3000000")
            );
        }
        assert_eq!(
            audio_response(&[], Some("bytes=0-")).status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
    }

    #[test]
    fn a_take_a_crash_left_in_a_protected_library_comes_in_at_the_next_start() {
        use lake_audio::capture::WavWriter;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _key) = protected(tmp.path(), "correct horse battery");
        unlock(&lib, "correct horse battery".into()).unwrap();
        let inbox = lib.root.join("inbox");
        let samples: Vec<i16> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as i16)
            .collect();
        // one take the program died on, and one that only just began
        let crashed = inbox.join("Recording 2026-12-24 09.00.00.wav");
        let sink = lake_core::library::take_sink(&crashed).unwrap().unwrap();
        let mut take = WavWriter::into_sink(sink, 48_000).unwrap();
        take.write(&samples).unwrap();
        std::mem::forget(take);
        let begun = inbox.join("Recording 2026-12-24 09.05.00.wav");
        let sink = lake_core::library::take_sink(&begun).unwrap().unwrap();
        std::mem::forget(WavWriter::into_sink(sink, 48_000).unwrap());
        // and a file that is no take of Lake's
        std::fs::write(inbox.join("notes.txt"), "not audio").unwrap();

        // a take somebody may still be recording is not at rest, and one
        // that lay unwritten for an hour is
        let hour = std::time::Duration::from_secs(3600);
        assert!(!at_rest(&crashed, hour));
        assert!(!at_rest(
            &inbox.join("no such take.wav"),
            std::time::Duration::ZERO
        ));
        let long_ago = std::time::SystemTime::now() - 2 * hour;
        let file = std::fs::File::options().write(true).open(&begun).unwrap();
        file.set_modified(long_ago).unwrap();
        drop(file);
        assert!(at_rest(&begun, hour));

        // Lake waits for the takes to be at rest, then ends them
        let before = std::fs::read(&crashed).unwrap();
        let rest = std::time::Duration::from_millis(300);
        let began = std::time::Instant::now();
        let takes = leftover_takes(&lib, rest);
        assert!(began.elapsed() >= rest);
        assert_eq!(takes, vec![crashed.clone()]);
        assert!(std::fs::read(&crashed).unwrap() != before);
        // and finds the same again, having nothing left to write
        let ended = std::fs::read(&crashed).unwrap();
        assert_eq!(leftover_takes(&lib, rest), vec![crashed.clone()]);
        assert!(std::fs::read(&crashed).unwrap() == ended);
        let (state, _jobs) = open_state(&lib).unwrap();
        // it is a whole WAV file now, still locked, with all but its last piece
        let frames = lake_core::library::decode(&crashed).unwrap().frames();
        assert!(frames > 200_000 - 40_000 && frames < 200_000, "{frames}");
        assert!(lake_core::vault::is_sealed(
            &std::fs::read(&crashed).unwrap()
        ));
        // and comes into the library like any take
        let index = state.index.lock().unwrap();
        let dir = lake_core::pipeline::ingest(&lib, &index, &crashed, &mut |_| {})
            .unwrap()
            .dir;
        let memory = Library::read_memory(&dir).unwrap();
        let source = Library::source_file(&dir, &memory).unwrap();
        assert_eq!(
            lake_core::library::decode(&source).unwrap().frames(),
            frames
        );
        // the one with nothing in it stays where it is
        assert!(begun.exists());

        // a plain library's inbox is left alone
        let plain = Library::open_or_create(tmp.path().join("Plain")).unwrap();
        std::fs::create_dir_all(plain.root.join("inbox")).unwrap();
        std::fs::write(plain.root.join("inbox").join("Recording.wav"), wav()).unwrap();
        assert!(leftover_takes(&plain, std::time::Duration::ZERO).is_empty());
    }

    #[test]
    fn a_plain_library_is_protected_from_the_app_and_opens_after() {
        use lake_core::vault::ExposeSecret;
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let take = tmp.path().join("take.wav");
        std::fs::write(&take, wav()).unwrap();
        {
            let index = Index::open(&lib).unwrap();
            lake_core::pipeline::ingest(&lib, &index, &take, &mut |_| {}).unwrap();
        }
        let plain = files(&lib.root.join("memories"));
        let everything = files(&lib.root);

        // only a start that was asked to, on a plain library, sets it up
        assert!(setup_asked(&lib, Some("protect")));
        assert!(!setup_asked(&lib, None) && !setup_asked(&lib, Some("something else")));
        let door = door(&lib, Some(Setup::Asked));
        let lock = lock_of(&door);
        assert!(lock.setting_up && lock.can_protect && !lock.protected && !lock.locked);

        // nothing happens before a passphrase is chosen, and not with a short one
        assert!(protect_now(&door, &[], None, &mut |_| true).is_err());
        let short = prepare_protecting_with(&door, "seven77".into(), 4).unwrap_err();
        assert!(short.to_string().contains("at least 8"), "{short}");
        let first = prepare_protecting_with(&door, "correct horse battery".into(), 4).unwrap();
        assert_eq!((first.words.len(), first.ask.len()), (24, 3));
        // choosing again makes another key
        let chosen = prepare_protecting_with(&door, "correct horse battery".into(), 4).unwrap();
        assert_ne!(chosen.words, first.words);

        // the wrong words back: nothing is written, and they can be typed again
        let wrong: Vec<String> = chosen.ask.iter().map(|_| "zebra".to_string()).collect();
        let refused = protect_now(&door, &wrong, None, &mut |_| true).unwrap_err();
        assert!(
            refused.to_string().contains("Nothing was changed"),
            "{refused}"
        );
        let right: Vec<String> = chosen
            .ask
            .iter()
            .map(|n| chosen.words[*n].clone())
            .collect();
        assert!(protect_now(&door, &right[..2], None, &mut |_| true).is_err());
        assert!(files(&lib.root) == everything);
        assert!(!lib.is_protected());

        // the right ones, typed as people type: every file is locked
        let typed: Vec<String> = right
            .iter()
            .map(|w| format!(" {} ", w.to_uppercase()))
            .collect();
        let mut steps = Vec::new();
        let report = protect_now(&door, &typed, None, &mut |step| {
            steps.push((step.done, step.of));
            true
        })
        .unwrap();
        assert_eq!(report.changed, plain.len());
        assert!(steps.last().is_some_and(|(done, of)| done == of));
        let lock = lock_of(&door);
        assert!(lock.protected && !lock.locked && !lock.setting_up && !lock.can_protect);
        assert!(lib.vault().unwrap().unwrap().state.is_none());
        for (path, bytes) in files(&lib.root.join("memories")) {
            assert!(lake_core::vault::is_sealed(&bytes), "{}", path.display());
        }
        // and the library is open, with what it held
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().list(10).unwrap().len(), 1);
        for (path, bytes) in &plain {
            assert!(
                lake_core::library::read(path).unwrap() == *bytes,
                "{}",
                path.display()
            );
        }
        drop(state);

        // a later start opens it with that passphrase, or with the words shown
        lib.lock();
        assert!(unlock(&lib, "correct horse battery!".into()).is_err());
        unlock(&lib, "correct horse battery".into()).unwrap();
        lib.lock();
        unlock(&lib, chosen.words.join(" ").into()).unwrap();
        let key = lib
            .vault()
            .unwrap()
            .unwrap()
            .unlock_with(&chosen.words.join(" ").into())
            .unwrap();
        assert_eq!(key.recovery_words().expose_secret(), chosen.words.join(" "));
        // it is not set up a second time
        assert!(!setup_asked(&lib, Some("protect")));
    }

    #[test]
    fn protecting_can_be_called_off_until_the_files_are_being_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let before = files(&lib.root);
        let asked = door(&lib, Some(Setup::Asked));
        prepare_protecting_with(&asked, "correct horse battery".into(), 4).unwrap();
        cancel_setup(&asked).unwrap();
        assert!(!lock_of(&asked).setting_up);
        // the key that was made is gone with it
        assert!(prepare_protecting_with(&asked, "correct horse battery".into(), 4).is_err());
        assert!(files(&lib.root) == before);
        assert!(!lib.is_protected());

        let locking = door(&lib, Some(Setup::Locking));
        assert!(cancel_setup(&locking).is_err());
        assert!(lock_of(&locking).setting_up);
    }

    #[test]
    fn lake_does_not_restart_to_protect_while_it_is_busy() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(cannot_protect_now(&state), None);
        *state.queued.lock().unwrap() = 1;
        assert!(cannot_protect_now(&state)
            .unwrap()
            .contains("still working"));
        *state.queued.lock().unwrap() = 0;
        *state.recording.lock().unwrap() = RecSlot::Starting;
        assert!(cannot_protect_now(&state).unwrap().contains("recording"));
        drop(state);

        let (lib, _key) = protected(&tmp.path().join("other"), "correct horse battery");
        unlock(&lib, "correct horse battery".into()).unwrap();
        let (state, _jobs) = open_state(&lib).unwrap();
        assert!(cannot_protect_now(&state).unwrap().contains("already"));
        // nor to turn protection off: its one recording is still to be transcribed
        assert!(cannot_unprotect_now(&state)
            .unwrap()
            .contains("still working"));
        *state.queued.lock().unwrap() = 0;
        assert_eq!(cannot_unprotect_now(&state), None);
        *state.recording.lock().unwrap() = RecSlot::Starting;
        assert!(cannot_unprotect_now(&state).unwrap().contains("recording"));
    }

    #[test]
    fn a_fingerprint_opens_a_protected_library_once_that_is_turned_on() {
        use lake_core::connections::keys::InMemory;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, _key) = protected(tmp.path(), "correct horse battery");
        let store = InMemory::default();
        let asked = std::cell::RefCell::new(Vec::<String>::new());
        let mut yes = |why: &str| {
            asked.borrow_mut().push(why.to_string());
            Ok(())
        };
        let mut no = |_: &str| Err("The fingerprint was not accepted.".to_string());

        // not offered without a reader, and off until it is turned on
        assert_eq!(touch_id_of(&lib, false, &store), TouchId::Unavailable);
        assert_eq!(touch_id_of(&lib, true, &store), TouchId::Off);
        let not_set_up = unlock_with_kept_key(&lib, &store, &mut yes).unwrap_err();
        assert!(
            not_set_up.to_string().contains("not set up"),
            "{not_set_up}"
        );
        assert!(!lib.is_unlocked());
        // a locked library has no key to keep
        assert!(set_touch_id_in(&lib, &store, true, &mut yes).is_err());

        // turned on from the open library, after a fingerprint
        unlock(&lib, "correct horse battery".into()).unwrap();
        assert!(set_touch_id_in(&lib, &store, true, &mut no).is_err());
        assert_eq!(touch_id_of(&lib, true, &store), TouchId::Off);
        set_touch_id_in(&lib, &store, true, &mut yes).unwrap();
        assert_eq!(touch_id_of(&lib, true, &store), TouchId::On);

        // the next start: no fingerprint, no key; with it, the library opens
        lib.lock();
        let refused = unlock_with_kept_key(&lib, &store, &mut no).unwrap_err();
        assert!(refused.to_string().contains("not accepted"), "{refused}");
        assert!(!lib.is_unlocked());
        unlock_with_kept_key(&lib, &store, &mut yes).unwrap();
        assert!(lib.is_unlocked());
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().list(10).unwrap().len(), 1);
        drop(state);
        // the passphrase opens it as before
        lib.lock();
        unlock(&lib, "correct horse battery".into()).unwrap();

        // turned off: the key leaves the store, and asks for no fingerprint
        let before = asked.borrow().len();
        set_touch_id_in(&lib, &store, false, &mut yes).unwrap();
        assert_eq!(asked.borrow().len(), before);
        assert_eq!(touch_id_of(&lib, true, &store), TouchId::Off);
        lib.lock();
        assert!(unlock_with_kept_key(&lib, &store, &mut yes).is_err());
        assert!(!lib.is_unlocked());

        // a plain library is never offered it
        let plain = Library::open_or_create(tmp.path().join("Plain")).unwrap();
        assert_eq!(touch_id_of(&plain, true, &store), TouchId::Unavailable);

        // a reader that cannot be used now: Settings is told why, for a
        // protected library only, and never where Lake has no such check
        let shut = Err(Some("The lid is closed.".to_string()));
        assert_eq!(
            touch_id_why_of(&lib, &shut).as_deref(),
            Some("The lid is closed.")
        );
        assert_eq!(touch_id_why_of(&lib, &Ok(())), None);
        assert_eq!(touch_id_why_of(&lib, &Err(None)), None);
        assert_eq!(touch_id_why_of(&plain, &shut), None);
        assert!(set_touch_id_in(&plain, &store, true, &mut yes).is_err());
    }

    #[test]
    fn a_library_left_half_protected_is_finished_as_it_is_opened() {
        use lake_core::vault::{is_sealed, switch, Key, Vault};
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let take = tmp.path().join("take.wav");
        std::fs::write(&take, wav()).unwrap();
        {
            let index = Index::open(&lib).unwrap();
            lake_core::pipeline::ingest(&lib, &index, &take, &mut |_| {}).unwrap();
        }
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, "correct horse battery".into(), 4)
            .unwrap();
        // cut off after its first file, as a crash or a closed terminal does
        assert!(switch::turn_on_from(&lib, &key, vault, None, &mut |_| false).is_err());
        lib.lock();
        let sealed = |lib: &Library| {
            let all = files(&lib.root.join("memories"));
            let locked = all.iter().filter(|(_, bytes)| is_sealed(bytes)).count();
            (locked, all.len())
        };
        let (locked, all) = sealed(&lib);
        assert!(0 < locked && locked < all, "{locked} of {all}");

        // the app shuts it like any protected library, and says what is left
        let lib = Library::open_or_create(&lib.root).unwrap();
        let door = door(&lib, None);
        let lock = lock_of(&door);
        assert!(lock.protected && lock.locked && lock.unfinished, "{lock:?}");
        assert!(setup_of(&lib, None).is_none());

        // what does not open it changes nothing
        let before = files(&lib.root);
        assert!(typed_key(&lib, &"correct horse batterx".into()).is_err());
        assert!(files(&lib.root) == before);

        // stopped again, it stays shut and unfinished
        let typed = || typed_key(&lib, &"correct horse battery".into()).unwrap();
        let stopped = open_with(&lib, typed(), None, &mut |_| false).unwrap_err();
        assert!(format!("{stopped:#}").contains("stopped"), "{stopped:#}");
        let lock = lock_of(&door);
        assert!(lock.locked && lock.unfinished, "{lock:?}");

        // the passphrase finishes it: every file locked, and the library open
        let playback = tmp.path().join("playback");
        let mut steps = Vec::new();
        open_with(&lib, typed(), Some(&playback), &mut |step| {
            steps.push((step.done, step.of));
            true
        })
        .unwrap();
        assert!(steps.last().is_some_and(|(done, of)| done == of));
        let (locked, all) = sealed(&lib);
        assert_eq!(locked, all);
        let lock = lock_of(&door);
        assert!(
            lock.protected && !lock.locked && !lock.unfinished,
            "{lock:?}"
        );
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().list(10).unwrap().len(), 1);

        // one whose unlocking stopped half way is asked about before it opens
        let mut vault = lib.vault().unwrap().unwrap();
        vault.state = Some(switch::TURNING_OFF.into());
        vault.save(&lib.root).unwrap();
        assert!(!protecting_unfinished(&lib));
        assert!(matches!(setup_of(&lib, None), Some(Setup::Off)));
    }

    #[test]
    fn protection_is_turned_off_from_the_app_and_the_library_opens_plain() {
        use lake_core::connections::keys::InMemory;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path(), "correct horse battery");
        // what the library holds, and a fingerprint that opens it
        let store = InMemory::default();
        unlock(&lib, "correct horse battery".into()).unwrap();
        set_touch_id_in(&lib, &store, true, &mut |_| Ok(())).unwrap();
        let held: Vec<(PathBuf, Vec<u8>)> = files(&lib.root.join("memories"))
            .into_iter()
            .map(|(path, locked)| {
                assert!(lake_core::vault::is_sealed(&locked), "{}", path.display());
                let plain = lake_core::library::read(&path).unwrap();
                (path, plain)
            })
            .collect();
        lib.lock();

        // only a start that was asked to, on a protected library
        assert!(setup_of(&lib, None).is_none());
        assert!(setup_of(&lib, Some("protect")).is_none());
        assert!(matches!(
            setup_of(&lib, Some("unprotect")),
            Some(Setup::Off)
        ));
        // without being asked nothing is unlocked
        let not_asked = door(&lib, None);
        assert!(unprotect_now(&not_asked, &key, &store, &mut |_| true).is_err());
        assert!(lib.is_protected());

        let door = door(&lib, Some(Setup::Off));
        let lock = lock_of(&door);
        assert_eq!(lock.turning_off, Some(TurningOff::Asked));
        assert!(lock.protected && lock.locked && !lock.setting_up);
        // the key of another library changes nothing
        let other = lake_core::vault::Key::generate();
        assert!(unprotect_now(&door, &other, &store, &mut |_| true).is_err());
        assert!(lib.vault().unwrap().unwrap().state.is_none());
        assert_eq!(lock_of(&door).turning_off, Some(TurningOff::Asked));

        // with what the passphrase gives, every file is a plain one again
        let vault = lib.vault().unwrap().unwrap();
        assert!(lake_core::vault::kept::kept_in(&store, &vault)
            .unwrap()
            .is_some());
        let typed = vault.unlock_with(&"correct horse battery".into()).unwrap();
        let mut steps = Vec::new();
        let report = unprotect_now(&door, &typed, &store, &mut |step| {
            steps.push((step.done, step.of));
            true
        })
        .unwrap();
        assert_eq!(report.changed, held.len());
        assert!(steps.last().is_some_and(|(done, of)| done == of));
        assert!(files(&lib.root.join("memories")) == held);
        assert!(!lib.root.join("vault.json").exists());
        let lock = lock_of(&door);
        assert!(!lock.protected && !lock.locked && lock.can_protect);
        assert_eq!(lock.turning_off, None);
        // the fingerprint's copy of the key is gone with the lock
        assert!(lake_core::vault::kept::kept_in(&store, &vault)
            .unwrap()
            .is_none());
        // and the library is open, with what it held
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().list(10).unwrap().len(), 1);
        assert!(cannot_unprotect_now(&state)
            .unwrap()
            .contains("not protected"));
    }

    #[test]
    fn the_passphrase_is_changed_and_the_words_shown_only_to_who_can_open_the_library() {
        use lake_core::connections::keys::InMemory;
        use lake_core::vault::ExposeSecret;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path(), "correct horse battery");
        unlock(&lib, "correct horse battery".into()).unwrap();
        let store = InMemory::default();
        let before = files(&lib.root.join("memories"));
        let words = key.recovery_words();
        let mut no_finger = |_: &str| -> Result<(), String> { Err("No fingerprint.".into()) };

        // not for a wrong passphrase, not without one where no fingerprint
        // opens the library, and not a passphrase that is too short
        let wrong = change_passphrase_in(
            &lib,
            Some("not the passphrase".into()),
            "staple battery horse".into(),
            4,
            &store,
            &mut no_finger,
        )
        .unwrap_err();
        assert!(wrong.contains("does not open this library"), "{wrong}");
        assert!(change_passphrase_in(
            &lib,
            None,
            "staple battery horse".into(),
            4,
            &store,
            &mut no_finger
        )
        .is_err());
        assert!(recovery_words_in(&lib, None, &store, &mut no_finger).is_err());
        assert!(recovery_words_in(&lib, Some("nope".into()), &store, &mut no_finger).is_err());
        let short = change_passphrase_in(
            &lib,
            Some("correct horse battery".into()),
            "short".into(),
            4,
            &store,
            &mut no_finger,
        )
        .unwrap_err();
        assert_eq!(short, "A passphrase needs at least 8 characters.");
        let vault = lib.vault().unwrap().unwrap();
        assert!(vault.unlock_with(&"correct horse battery".into()).is_ok());

        // the words are shown for the passphrase
        let shown = recovery_words_in(
            &lib,
            Some("correct horse battery".into()),
            &store,
            &mut no_finger,
        )
        .unwrap();
        assert_eq!(shown.join(" "), words.expose_secret());

        // changed: the new one opens, the old one does not, the words still
        // do, and no file of the library was touched
        change_passphrase_in(
            &lib,
            Some("correct horse battery".into()),
            "staple battery horse".into(),
            4,
            &store,
            &mut no_finger,
        )
        .unwrap();
        let vault = lib.vault().unwrap().unwrap();
        assert!(vault.unlock_with(&"correct horse battery".into()).is_err());
        assert!(vault.unlock_with(&"staple battery horse".into()).is_ok());
        assert!(vault.unlock_with(&words).is_ok());
        assert!(files(&lib.root.join("memories")) == before);
        lib.lock();
        unlock(&lib, "staple battery horse".into()).unwrap();

        // the recovery words stand in for a forgotten passphrase
        change_passphrase_in(
            &lib,
            Some(words.expose_secret().into()),
            "horse staple correct".into(),
            4,
            &store,
            &mut no_finger,
        )
        .unwrap();
        // and so does a fingerprint, where one opens the library
        set_touch_id_in(&lib, &store, true, &mut |_| Ok(())).unwrap();
        let mut asked = Vec::new();
        let mut finger = |what: &str| -> Result<(), String> {
            asked.push(what.to_string());
            Ok(())
        };
        change_passphrase_in(
            &lib,
            None,
            "battery correct staple".into(),
            4,
            &store,
            &mut finger,
        )
        .unwrap();
        let shown = recovery_words_in(&lib, None, &store, &mut finger).unwrap();
        assert_eq!(shown.join(" "), words.expose_secret());
        assert_eq!(
            asked,
            [
                "change your library's passphrase",
                "show your library's recovery words"
            ]
        );
        let vault = lib.vault().unwrap().unwrap();
        assert!(vault.unlock_with(&"battery correct staple".into()).is_ok());
        // the key a fingerprint opens is the same key as before
        assert!(lake_core::vault::kept::kept_in(&store, &vault)
            .unwrap()
            .is_some());
    }

    #[test]
    fn turning_protection_off_can_be_called_off_before_and_goes_on_after_it_started() {
        use lake_core::connections::keys::InMemory;
        let tmp = tempfile::tempdir().unwrap();
        let (lib, key) = protected(tmp.path(), "correct horse battery");
        let store = InMemory::default();
        let before = files(&lib.root);

        // called off: the library stays as it is, shut until its passphrase
        let asked = door(&lib, Some(Setup::Off));
        cancel_setup(&asked).unwrap();
        let lock = lock_of(&asked);
        assert_eq!(lock.turning_off, None);
        assert!(lock.protected && lock.locked);
        assert!(files(&lib.root) == before);

        // stopped after its first file: some are plain, the library says so
        let door = door(&lib, Some(Setup::Off));
        let stopped = unprotect_now(&door, &key, &store, &mut |_| false).unwrap_err();
        assert!(format!("{stopped:#}").contains("stopped"), "{stopped:#}");
        assert!(lib.is_protected());
        assert_eq!(lock_of(&door).turning_off, Some(TurningOff::Unfinished));
        // that cannot be called off, and a later start asks again by itself
        assert!(cancel_setup(&door).is_err());
        assert!(matches!(setup_of(&lib, None), Some(Setup::Off)));
        assert!(!protecting_unfinished(&lib));

        // asked again, it goes on where it stopped
        unprotect_now(&door, &key, &store, &mut |_| true).unwrap();
        assert!(!lib.is_protected());
        for (path, bytes) in files(&lib.root.join("memories")) {
            assert!(!lake_core::vault::is_sealed(&bytes), "{}", path.display());
        }
        let (state, _jobs) = open_state(&lib).unwrap();
        assert_eq!(state.index.lock().unwrap().list(10).unwrap().len(), 1);
    }

    #[test]
    fn only_the_library_and_the_notes_folder_are_shown_in_the_file_manager() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        let notes = tmp.path().join("Vault");
        let other = tmp.path().join("Documents");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(revealable(&lib), std::slice::from_ref(&lib.root));
        let mut cfg = lib.config().unwrap();
        cfg.export.path = notes.to_string_lossy().into_owned();
        cfg.save(&lib.config_path()).unwrap();
        let roots = revealable(&lib);
        assert!(inside(&lib.root, &roots));
        assert!(inside(&lib.root.join("memories"), &roots));
        // a folder Lake has not made yet
        assert!(inside(&lib.root.join("rules"), &roots));
        assert!(inside(&notes.join("Lake"), &roots));
        assert!(!inside(&other, &roots));
        assert!(!inside(tmp.path(), &roots));
        assert!(!inside(&lib.root.join("..").join("Documents"), &roots));
        assert!(!inside(Path::new("relative"), &roots));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, lib.root.join("out")).unwrap();
            assert!(!inside(&lib.root.join("out"), &roots));
        }
    }
}
