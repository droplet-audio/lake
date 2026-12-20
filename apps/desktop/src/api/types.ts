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
    diarizer?: string;
    diarize_seconds?: number;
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
  /** Who said it, as shown: "Me", a remembered name, or "Speaker 2". */
  speaker: string | null;
  /** The speaker's id in MemoryDetail.speakers ("S1"...). */
  speaker_id?: string | null;
  words: Word[];
}

/** One voice in a memory. */
export interface SpeakerInfo {
  id: string;
  label: string;
  /** The wearer. */
  me: boolean;
  /** The remembered person this is, if any. */
  voice_id: string | null;
  /** Why it has its name: the Droplet's two microphones, a remembered voice, you, or "" (a new voice). */
  source: "wearer-mics" | "voice" | "user" | "";
  /** Likeness to the remembered voice, 0..1. */
  confidence: number | null;
  talk_ms: number;
}

/** A person Lake knows by voice. */
export interface KnownVoice {
  id: string;
  name: string;
  me: boolean;
  samples: number;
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
  models: { transcriber: string; vad: string; language: string; threads: number; speakers: boolean };
  categories: Category[];
  export: { enabled: boolean; path: string; folder: string; template: ExportTemplate; attach_audio: boolean };
  hooks: { enabled: boolean; timeout_seconds: number };
  droplet: { auto_sync: boolean; delete_after_sync: boolean };
  audio: {
    clean: boolean;
    remove_hum: boolean;
    highpass_hz: number;
    merge_mics: boolean;
    denoise: boolean;
    denoise_max_db: number;
  };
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
  /** Empty until the speakers are labelled (or for one with no speech). */
  speakers: SpeakerInfo[];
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

// ---------- Droplet (USB) ----------

/** A button gesture: `count` clicks in a row, or a hold let go after `tenths` x 0.1 s. */
export type Gesture = { kind: "click"; count: number } | { kind: "hold"; tenths: number };
/** When a rule applies: any time, only when not recording, only while recording. */
export type GestureWhen = "always" | "idle" | "recording";
export type GestureEffect =
  | "clip"
  | "start"
  | "stop"
  | "toggle"
  | "preroll_on"
  | "preroll_off"
  | "preroll_toggle";

export type LightColour = "battery" | "red" | "orange" | "yellow" | "green" | "cyan" | "blue" | "purple" | "pink" | "white";
export type LightLength = "short" | "medium" | "long" | "glow";
/** The LED's answer that a gesture was recognised. */
export interface GestureLight {
  colour: LightColour;
  /** 1 to 4. */
  blinks: number;
  length: LightLength;
}

export interface GestureRule {
  gesture: Gesture;
  when: GestureWhen;
  effects: GestureEffect[];
  light?: GestureLight | null;
}

export interface GestureMap {
  /** Holding this long (x 0.1 s) switches the Droplet off. Mandatory. */
  power_off_tenths: number;
  rules: GestureRule[];
  max_rules: number;
  max_clicks: number;
  hold_min_tenths: number;
  power_off_min_tenths: number;
  power_off_max_tenths: number;
  /** The red countdown starts this long before power-off; holds stay below it. */
  countdown_tenths: number;
}

export interface DeviceStatus {
  recording: boolean;
  error: boolean;
  preroll_on: boolean;
  usb_power: boolean;
  charging: boolean;
  battery_mv: number | null;
  /** 1 red, 2 yellow, 3 green. */
  battery_color: number | null;
  preroll_s: number | null;
  preroll_min_s: number | null;
  preroll_max_s: number | null;
  led_pct: number | null;
  /** Recording time left on the device, seconds. */
  free_s: number | null;
}

export interface DeviceClip {
  id: number;
  /** Unix seconds by the Droplet's clock (approximate if time_approx). */
  start: number;
  duration_ms: number;
  bytes: number;
  flags: number;
  /** Being recorded right now; synced once it ends. */
  open: boolean;
  time_approx: boolean;
  /** Lake already has a copy. */
  synced: boolean;
}

export type SyncEvent =
  | { state: "running"; index: number; total: number; bytes: number; clip_bytes: number }
  | { state: "done"; imported: number; deleted: number; kept: number; errors: string[] };

export interface DeviceState {
  connected: boolean;
  /** The Droplet's own ID (its USB serial number), unique per device. */
  serial: string | null;
  hello: { protocol: number; firmware: string; free_bytes: number; clips: number; time_valid: boolean } | null;
  status: DeviceStatus | null;
  gestures: GestureMap | null;
  /** Set when the firmware cannot report a gesture map (too old). */
  gestures_error: string | null;
  clips: DeviceClip[];
  /** Why talking to the device failed, other than nothing being plugged in. */
  error: string | null;
}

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
  setCategory(id: string, category: string): Promise<Memory>;
  setTitle(id: string, title: string): Promise<Memory>;
  /** Says who a speaker is ("me" for the wearer, "" to unname). Lake remembers the voice. */
  nameSpeaker(id: string, speaker: string, name: string): Promise<MemoryDetail>;
  knownVoices(): Promise<KnownVoice[]>;
  /** Renames a remembered person in every memory. */
  renameVoice(voice: string, name: string): Promise<void>;
  forgetVoice(voice: string): Promise<void>;
  deleteMemory(id: string): Promise<void>;
  modelsStatus(): Promise<ModelStatus[]>;
  pullModel(id: string): Promise<void>;
  getConfig(): Promise<Config>;
  setConfig(config: Config): Promise<Config>;
  exportAll(): Promise<number>;
  reindex(): Promise<number>;
  reveal(path: string): Promise<void>;
  /** The Droplet on USB, if any. Never throws for "not plugged in". */
  deviceState(): Promise<DeviceState>;
  /** Stores the map on the Droplet and returns what it now holds. */
  setGestures(powerOffTenths: number, rules: GestureRule[]): Promise<GestureMap>;
  /** Preroll length in seconds, stored on the Droplet (preroll_min_s..preroll_max_s). */
  setPreroll(seconds: number): Promise<void>;
  /** Copies new clips into the library and imports them; with deleteAfter,
   * removes each from the Droplet once its copy reads back whole. Progress
   * comes through onDeviceSync. */
  deviceSync(deleteAfter: boolean): Promise<void>;
  /** Lets go of the USB interface (the tab closed), so other tools can use it. */
  deviceRelease(): Promise<void>;

  // Events
  onStatus(cb: (status: Status) => void): Promise<Unlisten>;
  onProgress(cb: (progress: ProgressEvent) => void): Promise<Unlisten>;
  onRecording(cb: (status: RecordingStatus) => void): Promise<Unlisten>;
  onMemoryUpdated(cb: (id: string) => void): Promise<Unlisten>;
  onDeviceSync(cb: (e: SyncEvent) => void): Promise<Unlisten>;
  onModelProgress(cb: (progress: ModelProgressEvent) => void): Promise<Unlisten>;
  onModelsChanged(cb: (payload: void) => void): Promise<Unlisten>;
  onDragDrop(cb: (event: DragDropEvent) => void): Promise<Unlisten>;

  // Host helpers
  audioUrl(path: string): string;
  pickAudioFiles(): Promise<string[]>;
  pickFolder(): Promise<string | null>;
}
