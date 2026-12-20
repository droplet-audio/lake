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
  | { state: "attention"; message: string; action: string | null }; // action: "download-model" | "retry-model" | "download-router" | null

export type MemoryStatus = "transcribing" | "labelling" | "done" | "failed";

export interface MemorySummary {
  id: string;
  dir: string;
  created_at: string;
  started_at: string | null;
  when: string; // RFC 3339 UTC
  duration_ms: number;
  title: string;
  /** Label ids (see `LabelInfo`), in the order Lake lists them. */
  labels: string[];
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
  /** Every label's score from the router, with the passage behind each label that is on. */
  routing: LabelScore[];
  /** Labels the person set by hand; they always win. */
  label_overrides: Record<string, boolean>;
  /** Labels added by hook scripts. */
  hook_labels: string[];
  actions: string[];
  consent: "unknown" | "announced" | "oneparty";
  stages: Record<string, StageRecord>;
  provenance: {
    lake_version: string;
    transcriber?: string;
    transcriber_model?: string;
    router?: string;
    route_ms?: number;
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

export interface Evidence {
  text: string;
  /** Where the passage starts in the audio, when the transcript has word times. */
  start_ms: number | null;
}

export interface LabelScore {
  label: string;
  score: number;
  on: boolean;
  /** The passage that carried the label (labels that are on only). */
  evidence?: Evidence;
}

export type ExportTemplate = "obsidian" | "markdown";

export interface Config {
  library: { format: number };
  models: { transcriber: string; vad: string; router: string; language: string; threads: number };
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

/** One of Lake's fixed labels and how many memories carry it. */
export interface LabelInfo {
  id: string;
  name: string;
  description: string;
  count: number;
}

export interface LibraryInfo {
  path: string;
  count: number;
  labels: LabelInfo[];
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
  /** Turn a label on or off by hand, or hand it back to Lake with `null`. */
  setLabel(id: string, label: string, on: boolean | null): Promise<Memory>;
  setTitle(id: string, title: string): Promise<Memory>;
  /** A memory is open: load the sorting model in the background if it was unloaded while idle. */
  warmRouter(): Promise<void>;
  deleteMemory(id: string): Promise<void>;
  modelsStatus(): Promise<ModelStatus[]>;
  pullModel(id: string): Promise<void>;
  getConfig(): Promise<Config>;
  setConfig(config: Config): Promise<Config>;
  exportAll(): Promise<number>;
  reindex(): Promise<number>;
  reveal(path: string): Promise<void>;

  // Events
  onStatus(cb: (status: Status) => void): Promise<Unlisten>;
  onProgress(cb: (progress: ProgressEvent) => void): Promise<Unlisten>;
  onRecording(cb: (status: RecordingStatus) => void): Promise<Unlisten>;
  onMemoryUpdated(cb: (id: string) => void): Promise<Unlisten>;
  onModelProgress(cb: (progress: ModelProgressEvent) => void): Promise<Unlisten>;
  onModelsChanged(cb: (payload: void) => void): Promise<Unlisten>;
  onDragDrop(cb: (event: DragDropEvent) => void): Promise<Unlisten>;

  // Host helpers
  audioUrl(path: string): string;
  pickAudioFiles(): Promise<string[]>;
  pickFolder(): Promise<string | null>;
}
