# Desktop UI ↔ core contract

The React UI talks to the Rust backend only through these Tauri commands and
events (`apps/desktop/src-tauri/src/lib.rs`). In a plain browser (`pnpm dev`
without Tauri) the UI runs against a mock that implements the same contract.

## Commands (`invoke`)

| Command | Arguments | Returns |
|---|---|---|
| `library_info` | – | `{ path, count, categories: [{name, count}], config: Config, status: Status, version }` |
| `list_memories` | `{ limit?: number }` | `MemorySummary[]` newest first |
| `get_memory` | `{ id }` | `{ memory: Memory, transcript: Transcript \| null, peaks: Peaks \| null, audio_path: string \| null, note: string, dir: string }` |
| `import_paths` | `{ paths: string[] }` | number of files queued (folders are expanded) |
| `prime_recording` | – | – (looks the microphone up ahead of a click; silent, nothing opens) |
| `start_recording` | – | `RecordingStatus` `starting` at once; `lake://recording` says when audio flows (into `<library>/inbox`) |
| `stop_recording` | – | `{ duration_ms, imported }`; the take is queued like an import, or dropped when under 500 ms; during `starting` it cancels |
| `recording_state` | – | `RecordingStatus` |
| `resume_memory` | `{ id }` | – |
| `search` | `{ query }` | `[{ id, snippet, rank }]` |
| `set_category` | `{ id, category }` | `Memory` (Lake learns from it) |
| `set_title` | `{ id, title }` | `Memory` |
| `delete_memory` | `{ id }` | – |
| `models_status` | – | `[{ spec: ModelSpec, installed, path }]` |
| `pull_model` | `{ id }` | – (progress by events) |
| `get_config` / `set_config` | – / `{ config }` | `Config` |
| `export_all` | – | notes written |
| `reindex` | – | memories indexed |
| `reveal` | `{ path }` | opens the folder in the file manager |
| `update_info` | – | `UpdateInfo` |
| `update_check` | – | `UpdateInfo` once the check (and any download) is done; a check already running is joined |
| `update_set_prefs` | `{ auto?: boolean, channel?: "stable" \| "beta" }` | `UpdateInfo`; turning checks on checks at once when due, switching channel drops a download made for the other one |
| `update_restart` | – | installs the downloaded update and reopens Lake; rejected with a sentence while Lake records, imports or downloads a model |

## Events (`listen`)

| Event | Payload |
|---|---|
| `lake://status` | `Status` |
| `lake://progress` | `{ memory_id, stage, fraction, message }` |
| `lake://recording` | `RecordingStatus`: `starting` on the click, then every 100 ms while recording (`level` is the loudest RMS since the last event, for a waveform), `idle` on stop, `failed` when the microphone cannot open |
| `lake://memory-updated` | `id` (string; empty = refresh the list) |
| `lake://model-progress` | `{ id, done, total, finished?, error? }` |
| `lake://models-changed` | – |
| `lake://update` | `UpdateInfo`, whole, on every change (checking, download progress at most 10 a second, ready, errors) |
| `tauri://drag-drop` | Tauri's own: `{ paths: string[] }` → call `import_paths` |

## Types

```ts
type Status =
  | { state: "ready" }
  | { state: "working"; queued: number; memory_id: string | null; stage: string; fraction: number; message: string }
  | { state: "attention"; message: string; action: string | null };   // action: "download-model" | "retry-model" | null

type UpdatePhase =
  | { state: "idle" } | { state: "checking" } | { state: "up-to-date" }
  | { state: "downloading"; version: string; done: number; total: number | null }
  | { state: "ready"; version: string; notes: string; rollback: boolean }   // installs on quit or update_restart
  | { state: "installing"; version: string }
  | { state: "error"; message: string };                                   // one sentence for people

interface UpdateInfo {
  supported: boolean; reason: string | null;        // false for developer builds
  current: string; channel: "stable" | "beta";
  auto: boolean | null;                              // null until the person chose
  consent: "ask" | "opt-in"; feed_host: string | null; last_checked: string | null;
  phase: UpdatePhase;
}

type RecordingStatus =
  | { state: "idle" }
  | { state: "starting" }
  | { state: "recording"; started_at: string; elapsed_ms: number; level: number; device: string } // level: peak RMS 0..1
  | { state: "failed"; message: string };

interface MemorySummary {
  id: string; dir: string; created_at: string; started_at: string | null; when: string; // RFC 3339 UTC
  duration_ms: number; title: string; category: string | null; tags: string[]; people: string[];
  summary: string | null; language: string | null; source_kind: "file" | "droplet"; source_name: string | null;
  status: "transcribing" | "labelling" | "done" | "failed";
}

interface Memory extends Omit<MemorySummary, "dir" | "when" | "status" | "source_kind" | "source_name"> {
  schema: number; source: { kind: string; original_name?: string; original_path?: string; file?: string };
  start_estimated: boolean; category_confidence: number | null; category_source: "lake" | "user" | "hook" | null;
  actions: string[]; consent: "unknown" | "announced" | "oneparty";
  stages: Record<string, { state: "pending" | "done" | "failed"; at: string; error?: string }>;
  provenance: { lake_version: string; transcriber?: string; transcriber_model?: string; classifier?: string; enricher?: string; transcribe_seconds?: number };
  exports: { target: string; path: string; at: string; sha256: string }[];
  extra: Record<string, unknown>;
}

interface Transcript { schema: number; engine: string; model: string; language: string | null; segments: Segment[] }
interface Segment { start_ms: number; end_ms: number; text: string; speaker: string | null; words: Word[] }
interface Word { start_ms: number; end_ms: number; text: string; confidence: number | null }
interface Peaks { buckets: number; duration_ms: number; values: [number, number][] }  // [min, max] per bucket

interface Config {
  library: { format: number };
  models: { transcriber: string; vad: string; language: string; threads: number };
  categories: { name: string; description: string }[];
  export: { enabled: boolean; path: string; folder: string; template: "obsidian" | "markdown"; attach_audio: boolean };
  hooks: { enabled: boolean; timeout_seconds: number };
}

interface ModelSpec { id: string; kind: string; name: string; url: string; sha256: string; size: number; license: string; languages: string[]; notes: string }
```

Audio playback: `convertFileSrc(audio_path)` from `@tauri-apps/api/core` gives a URL the
webview's `<audio>` can play (asset protocol). Platform note: WKWebView on macOS before
15.4 and WebKitGTK without GStreamer plugins may not play Ogg/Opus; native playback in Rust
is the planned fix (docs/PHASE0.md §5.5).
