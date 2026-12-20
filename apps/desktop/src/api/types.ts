// Types of the desktop UI <-> core contract (docs/UI-API.md).

export type Status =
  | { state: "ready" }
  | {
      state: "working";
      queued: number;
      memory_id: string | null;
      stage: string;
      fraction: number;
      message: string;
    }
  | { state: "attention"; message: string; action: string | null }; // action: "download-model" | "retry-model" | null

export type MemoryStatus = "transcribing" | "labelling" | "done" | "failed";

export interface MemorySummary {
  id: string;
  dir: string;
  created_at: string;
  started_at: string | null;
  when: string; // RFC 3339 UTC
  duration_ms: number;
  title: string;
  category: string | null;
  tags: string[];
  people: string[];
  summary: string | null;
  language: string | null;
  source_kind: "file" | "droplet";
  source_name: string | null;
  status: MemoryStatus;
}

export interface StageRecord {
  state: "pending" | "done" | "failed";
  at: string;
  error?: string;
}

export interface Memory extends Omit<MemorySummary, "dir" | "when" | "status" | "source_kind" | "source_name"> {
  schema: number;
  source: { kind: string; original_name?: string; original_path?: string; file?: string };
  start_estimated: boolean;
  category_confidence: number | null;
  category_source: "lake" | "user" | "hook" | null;
  actions: string[];
  consent: "unknown" | "announced" | "oneparty";
  stages: Record<string, StageRecord>;
  provenance: {
    lake_version: string;
    transcriber?: string;
    transcriber_model?: string;
    classifier?: string;
    enricher?: string;
    transcribe_seconds?: number;
  };
  exports: { target: string; path: string; at: string; sha256: string }[];
  extra: Record<string, unknown>;
}

export interface Word {
  start_ms: number;
  end_ms: number;
  text: string;
  confidence: number | null;
}

export interface Segment {
  start_ms: number;
  end_ms: number;
  text: string;
  speaker: string | null;
  words: Word[];
}

export interface Transcript {
  schema: number;
  engine: string;
  model: string;
  language: string | null;
  segments: Segment[];
}

/** [min, max] per bucket, each in -1..1. */
export interface Peaks {
  buckets: number;
  duration_ms: number;
  values: [number, number][];
}

export interface Category {
  name: string;
  description: string;
}

export type ExportTemplate = "obsidian" | "markdown";

export interface Config {
  library: { format: number };
  models: { transcriber: string; vad: string; language: string; threads: number };
  categories: Category[];
  export: { enabled: boolean; path: string; folder: string; template: ExportTemplate; attach_audio: boolean };
  hooks: { enabled: boolean; timeout_seconds: number };
}

export interface ModelSpec {
  id: string;
  kind: string;
  name: string;
  url: string;
  sha256: string;
  size: number;
  license: string;
  languages: string[];
  notes: string;
}

export interface ModelStatus {
  spec: ModelSpec;
  installed: boolean;
  path: string;
}

export interface CategoryCount {
  name: string;
  count: number;
}

export interface LibraryInfo {
  path: string;
  count: number;
  categories: CategoryCount[];
  config: Config;
  status: Status;
  version: string;
}

export interface MemoryDetail {
  memory: Memory;
  transcript: Transcript | null;
  peaks: Peaks | null;
  audio_path: string | null;
  note: string;
  dir: string;
}

export interface SearchHit {
  id: string;
  /** Matches are wrapped in `[` and `]`, ellipses are `…`. */
  snippet: string;
  rank: number;
}

export type RecordingStatus =
  | { state: "idle" }
  | { state: "starting" }
  | { state: "recording"; started_at: string; elapsed_ms: number; level: number; device: string } // level: peak RMS 0..1 since the last event
  | { state: "failed"; message: string };

export interface RecordingResult {
  duration_ms: number;
  /** False when the take was too short to keep. */
  imported: boolean;
}

export interface ProgressEvent {
  memory_id: string;
  stage: string;
  fraction: number;
  message: string;
}

export interface ModelProgressEvent {
  id: string;
  done: number;
  total: number;
  finished?: boolean;
  error?: string;
}

/** Simplified view of Tauri's drag-drop payload. */
export type DragDropEvent =
  | { type: "enter"; paths: string[] }
  | { type: "over" }
  | { type: "drop"; paths: string[] }
  | { type: "leave" };

export type Unlisten = () => void;

/** Everything the UI needs from the host, implemented by `tauri.ts` and `mock.ts`. */
export type UpdateChannel = "stable" | "beta";

export type UpdatePhase =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "up-to-date" }
  | { state: "downloading"; version: string; done: number; total: number | null }
  | { state: "ready"; version: string; notes: string; rollback: boolean }
  | { state: "installing"; version: string }
  | { state: "error"; message: string };

/** Everything about updates, sent whole on every change (`lake://update`). */
export interface UpdateInfo {
  /** False for builds that cannot update themselves (developer builds); `reason` says why. */
  supported: boolean;
  reason: string | null;
  current: string;
  channel: UpdateChannel;
  /** null until the person has chosen. */
  auto: boolean | null;
  /** "ask": the first launch asks; "opt-in": checks stay off until turned on in Settings. */
  consent: "ask" | "opt-in";
  feed_host: string | null;
  last_checked: string | null; // RFC 3339
  phase: UpdatePhase;
}

export interface LakeApi {
  // Commands
  libraryInfo(): Promise<LibraryInfo>;
  listMemories(limit?: number): Promise<MemorySummary[]>;
  getMemory(id: string): Promise<MemoryDetail>;
  importPaths(paths: string[]): Promise<number>;
  /** Look the microphone up ahead of a click (hover); cheap and silent. */
  primeRecording(): Promise<void>;
  startRecording(): Promise<RecordingStatus>;
  stopRecording(): Promise<RecordingResult>;
  recordingState(): Promise<RecordingStatus>;
  resumeMemory(id: string): Promise<void>;
  search(query: string): Promise<SearchHit[]>;
  setCategory(id: string, category: string): Promise<Memory>;
  setTitle(id: string, title: string): Promise<Memory>;
  deleteMemory(id: string): Promise<void>;
  modelsStatus(): Promise<ModelStatus[]>;
  pullModel(id: string): Promise<void>;
  getConfig(): Promise<Config>;
  setConfig(config: Config): Promise<Config>;
  exportAll(): Promise<number>;
  reindex(): Promise<number>;
  reveal(path: string): Promise<void>;
  updateInfo(): Promise<UpdateInfo>;
  /** Check now; resolves when the check (and any download) is done. */
  updateCheck(): Promise<UpdateInfo>;
  updateSetPrefs(prefs: { auto?: boolean; channel?: UpdateChannel }): Promise<UpdateInfo>;
  /** Install the downloaded update and reopen Lake; rejects with the reason while Lake is busy. */
  updateRestart(): Promise<void>;

  // Events
  onStatus(cb: (status: Status) => void): Promise<Unlisten>;
  onProgress(cb: (progress: ProgressEvent) => void): Promise<Unlisten>;
  onRecording(cb: (status: RecordingStatus) => void): Promise<Unlisten>;
  onMemoryUpdated(cb: (id: string) => void): Promise<Unlisten>;
  onModelProgress(cb: (progress: ModelProgressEvent) => void): Promise<Unlisten>;
  onModelsChanged(cb: (payload: void) => void): Promise<Unlisten>;
  onDragDrop(cb: (event: DragDropEvent) => void): Promise<Unlisten>;
  onUpdate(cb: (info: UpdateInfo) => void): Promise<Unlisten>;

  // Host helpers
  audioUrl(path: string): string;
  pickAudioFiles(): Promise<string[]>;
  pickFolder(): Promise<string | null>;
}
