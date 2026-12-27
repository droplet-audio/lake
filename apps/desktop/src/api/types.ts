// Types of the desktop UI <-> core contract (docs/UI-API.md).
import type { OpenedResult, ShownResult } from "../lib/moments";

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
  /** The services that wrote something a rule added to it: "claude", "chatgpt". */
  added_by?: string[];
}

export interface StageRecord {
  state: "pending" | "done" | "failed";
  at: string;
  error?: string;
}

export interface Memory extends Omit<MemorySummary, "dir" | "when" | "status" | "source_kind" | "source_name"> {
  schema: number;
  source: {
    kind: string;
    original_name?: string;
    original_path?: string;
    file?: string;
    /** Where the button press that made a Droplet clip falls, in ms from its start. Absent for a file and for a clip no press made. */
    press_ms?: number;
  };
  start_estimated: boolean;
  /** Every label's score from the router, with the passage behind each label that is on. */
  routing: LabelScore[];
  /** The parts of the clip Lake heard as TV, radio or a podcast: not the wearer's own words. */
  media_parts?: TimeRange[];
  /** "user" once the title was typed by hand; Lake then leaves it alone. "rule" when a rule set it. */
  title_by?: string;
  /** Texts rules added to the memory, oldest first. Absent when none. */
  /** `by`: the service that wrote it, "claude" or "chatgpt", when one did. */
  additions?: { id: string; title: string; text: string; at: string; by?: string }[];
  /** Labels the person set by hand; they always win. */
  label_overrides: Record<string, boolean>;
  /** Labels added by hook scripts. */
  hook_labels: string[];
  actions: string[];
  /** To-dos the person ticked off: text to when. Absent when none are. */
  done?: Record<string, string>;
  /** What rules put in Needs you for this memory. Absent when nothing. */
  needs?: { text: string; by: string; at: string; ask?: StepAsk }[];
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
    diarizer?: string;
    diarize_seconds?: number;
  };
  exports: { target: string; path: string; at: string; sha256: string }[];
  extra: Record<string, unknown>;
}

export interface TimeRange {
  start_ms: number;
  end_ms: number;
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
  models: { transcriber: string; vad: string; router: string; titler: string; language: string; threads: number; speakers: boolean };
  export: { enabled: boolean; path: string; folder: string; template: ExportTemplate; attach_audio: boolean };
  hooks: { enabled: boolean; timeout_seconds: number };
  droplet: { auto_sync: boolean; delete_after_sync: boolean };
  /** `remember`: keep past searches and the result opened from each, on this computer. */
  search: { remember: boolean };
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

/** One of Lake's fixed labels and how many memories carry it. */
export interface LabelInfo {
  id: string;
  name: string;
  description: string;
  count: number;
  /** Which own-label colour it wears (tokens `--label-own-N`); 0 for the router's labels. */
  color: number;
  /** Made by the person, so it can be removed. */
  own: boolean;
}

export interface LibraryInfo {
  path: string;
  count: number;
  labels: LabelInfo[];
  config: Config;
  status: Status;
  version: string;
}

/** Whether the library is a protected one (its files locked with a key), and whether Lake holds that key yet. */
export interface LibraryLock {
  path: string;
  protected: boolean;
  /** Nothing in the library can be read until `unlockLibrary` succeeds. */
  locked: boolean;
  /** Protecting it was started and cut off: `unlockLibrary` and `unlockWithTouchId` lock the files that are still plain first (`onProtecting`). */
  unfinished: boolean;
  /** A plain library waiting to be protected (`prepareProtecting`, `protectLibrary`, `cancelProtecting`): nothing else works until then. */
  setting_up: boolean;
  /**
   * A protected library waiting to be made plain again (`unprotectLibrary`, `unprotectWithTouchId`): nothing else
   * works until then. `asked`: in Settings just before this start, and `cancelUnprotecting` calls it off.
   * `unfinished`: the unlocking was started and cut off, and has to be finished before the library opens.
   */
  turning_off: "asked" | "unfinished" | null;
  /** A plain library that this build of Lake can protect (`beginProtecting`). */
  can_protect: boolean;
  /** Whether a fingerprint (Touch ID on a Mac) opens this library on this computer. */
  touch_id: TouchId;
  /** A protected library on a computer whose fingerprint check cannot be used now: the system's reason. */
  touch_id_why: string | null;
}

/** `unavailable`: a plain library, or no fingerprint check Lake can use here. `on`: `unlockWithTouchId` opens the library. */
export type TouchId = "unavailable" | "off" | "on";

/** The 24 recovery words of a key just made, and which of them are asked back (counted from 0). */
export interface RecoveryWords {
  words: string[];
  ask: number[];
}

/** What turning a library's protection off did. */
export interface Unprotected {
  /** Files unlocked. */
  files: number;
  bytes: number;
  /** Files left as they are (links, files locked with another key). */
  left: number;
}

/** What protecting a library did. */
export interface Protected {
  files: number;
  bytes: number;
  /** Files left as they are (links, files locked with another key). */
  left: number;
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

/** One place in a memory that fits a search. */
export interface Moment {
  /** Where the quote is in the recording; both 0 when the match is the title. */
  start_ms: number;
  end_ms: number;
  /** Matches are wrapped in `[` and `]`, ellipses are `…`. */
  snippet: string;
  speaker: string | null;
  /** 0 to 1, higher fits better. */
  score: number;
  /** Every word of the search is in this passage or in the memory's title. */
  all_words: boolean;
  in_title: boolean;
  /** No word of the search is in the quote: the passage is close to it in meaning. */
  by_meaning: boolean;
  /** Words of the quote that stand for a typed word nobody said as typed (the nearest spelling). */
  near: string[];
  /** Why it is listed: every word is there, every word once near spellings count, some words are missing, or none is there and it is close in meaning. Results come ordered by this, then by `score`. */
  fit: "words" | "near" | "some" | "meaning";
}

/** A memory a search found: its best moment, then other moments of it that fit. */
export interface SearchHit extends Moment {
  id: string;
  rank: number;
  more: Moment[];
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
  /**
   * What Lake is doing: fetching the model, checking the download against its
   * checksum, or unpacking it. `done` and `total` are bytes of that step.
   * Absent means "download".
   */
  step?: "download" | "check" | "unpack";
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
export type UpdateChannel = "stable" | "beta";

export type UpdatePhase =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "up-to-date" }
  /** Check now found this version; nothing is downloaded until `updateDownload`. */
  | { state: "available"; version: string; notes: string; rollback: boolean }
  | { state: "downloading"; version: string; done: number; total: number | null }
  | { state: "ready"; version: string; notes: string; rollback: boolean }
  | { state: "installing"; version: string }
  | { state: "error"; message: string };

/** Whether Lake opens when the person logs in. The operating system keeps the answer. */
export interface LoginItem {
  /** False for a copy that was not installed (a developer build): the switch is not shown. */
  supported: boolean;
  enabled: boolean;
}

/** Everything about updates, sent whole on every change (`lake://update`). */
export interface UpdateInfo {
  /** False for builds that cannot update themselves (developer builds); `reason` says why. */
  supported: boolean;
  reason: string | null;
  current: string;
  channel: UpdateChannel;
  /** null until the person has chosen. */
  auto: boolean | null;
  /** "on": checks are on until turned off in Settings; "ask": the first launch asks; "opt-in": off until turned on. */
  consent: "on" | "ask" | "opt-in";
  feed_host: string | null;
  last_checked: string | null; // RFC 3339
  phase: UpdatePhase;
}

/** One test of a plain rule: `labels has reminder`, `text any_of [..]`. */
export interface SimpleCond {
  field: string;
  op: string;
  values: string[];
}

/** One action of a plain rule and what it is handed. */
export interface SimpleAct {
  action: string;
  args: Record<string, string>;
  /** What it is handed that is yes or no: `ask_first`, `search`. */
  flags?: Record<string, boolean>;
  /** For an action that fills fields: what the rule says about each, by the service's id. One not here is left to Claude. */
  fields?: Record<string, SimpleField>;
}

/** A prompt kept in the library's prompts folder. A rule copies it in; changing it later changes no rule. */
export interface SavedPrompt {
  name: string;
  text: string;
}

/** What a rule says about one field: always this value (which may use `{{ … }}`), or always empty. */
export interface SimpleField {
  name: string;
  always?: string;
  empty?: boolean;
}

/**
 * A rule plain enough for the builder. Every test of a group must hold and one
 * group is enough: `a and b or c` is the groups `[a, b]` and `[c]`.
 */
export interface SimpleRule {
  /** "" for a rule that is not saved yet. */
  id: string;
  title: string;
  groups: SimpleCond[][];
  then: SimpleAct[];
}

/** A rule as the Rules screen shows it. */
export interface RuleView {
  id: string;
  title: string;
  /** The file it is in, or "built in". */
  file: string;
  on: boolean;
  when: string[];
  /** Its condition on one line, as written; empty when it always holds. */
  cond: string;
  /** Its actions; `title` is what a plugin calls its action. */
  then: { action: string; title: string | null }[];
  /** The rule as the builder holds it; null for one with more to it. */
  simple: SimpleRule | null;
  /** Made in the app, so the app may change or remove it. */
  editable: boolean;
  /** Memories it acted on in the last seven days. */
  ran_week: number;
  last_ran: string | null; // RFC 3339
}

export interface RuleProblem {
  file: string;
  rule: string | null;
  /** false: a warning, the rule still runs. */
  error: boolean;
  message: string;
}

export interface RuleListing {
  folder: string;
  rules: RuleView[];
  problems: RuleProblem[];
}

/** A step of a rule that stopped and asks for the person (docs/RULES.md). */
export interface StepAsk {
  /** `approve`: it waits for a yes before it sends. `failed`: retry it. `unknown`: it may have run when Lake stopped. `edited`: a result was made again beside the person's. */
  kind: "approve" | "failed" | "unknown" | "edited" | "setup" | "cap";
  rule: string;
  /** Which of the rule's steps, from 1. */
  step: number;
  /** For `setup` and `cap`: the connection the step needs. */
  connection?: string;
  /** For `approve`: `own` when the step only touches the person's own space. */
  reach?: "own" | "others";
}

/** One value a step sends out, with where it came from. */
export interface StepValue {
  name: string;
  value: unknown;
  /** The sentence the value was read from. */
  source?: string;
  /** Who chose it: `claude`, `rule`, `memory`, `lake` or `you`. */
  by?: string;
  /** Why it is empty, when a check emptied it. */
  note?: string;
}

/** What a step made: a document, or named values. */
export type Made = { kind: "document"; title: string; body: string; sources?: string[]; assumed?: string[]; incomplete?: boolean } | { kind: "fields"; fields: StepValue[] };

/** One step of a rule tried on paper. */
export interface TriedStep {
  action: string;
  ok: boolean;
  /** What it would do, or why it could not. */
  note: string;
  /** The name its result goes by. */
  into?: string;
  made?: Made;
  /** RFC 3339: the result shown is the one a real run made then. Without it, a result is only a stand-in. */
  reused?: string;
  /** For a step that sends something out: what it would send. */
  values?: StepValue[];
}

/** A rule tried on a memory. `holds` says whether its condition holds there; the steps are tried either way. */
export interface TriedRule {
  holds: boolean;
  steps: TriedStep[];
}

/** What the person decides about a step that asks. */
export type StepAnswer = "send" | "dont_send" | "retry" | "done";

/** One time a rule acted. */
export interface RuleActivity {
  at: string; // RFC 3339
  memory_id: string | null;
  memory_title: string;
  rule: string;
  rule_title: string;
  /** `state` and `values` are there for a step of a rule with steps: how it stands, and what it sent or would send. */
  did: { step: number; action: string; ok: boolean; note: string; state?: string; values?: StepValue[] }[];
  undone: boolean;
  can_undo: boolean;
}

export interface PluginView {
  name: string;
  version: string;
  os: string[];
  /** Its folder; null for a plugin that ships inside Lake. */
  dir: string | null;
  actions: { id: string; title: string }[];
  /** Why Lake does not load it, if it does not. */
  problem: string | null;
}

/** One screen of setting a connection up. */
export type ConnectionSetupStep =
  | { kind: "key"; label: string; help: string; page: string }
  | { kind: "choose"; id: string; label: string; help: string; default: string };

export interface ConnectionChoice {
  value: string;
  label: string;
}

/** A connection to one outside service, as its declaration and the person's setup say (docs/CONNECTIONS.md). */
export interface ConnectionStatus {
  id: string;
  name: string;
  about: string;
  /** The only hosts it may reach. */
  hosts: string[];
  sends: string;
  never: string;
  costs: string;
  keeps: string;
  caps: { name: string; label: string; default: number }[];
  on: boolean;
  /** `null` when the keychain could not be asked. */
  has_key: boolean | null;
  settings: Record<string, string>;
  setup: ConnectionSetupStep[];
  actions: { id: string; title: string; reach: "inside" | "own" | "others"; makes: "document" | "fields" | null; slow: boolean }[];
  used: { name: string; label: string; cap: number; today: number }[];
}

export interface PluginList {
  folder: string;
  scripts_folder: string;
  /** The files in the scripts folder. */
  scripts: string[];
  plugins: PluginView[];
}

export interface LakeApi {
  // Commands
  /** Asked before anything else: every other command needs the library unlocked. */
  libraryLock(): Promise<LibraryLock>;
  /** Opens a protected library with its passphrase or its 24 recovery words; rejects with a sentence when they do not open it. */
  unlockLibrary(secret: string): Promise<void>;
  /** Opens a protected library after a fingerprint, when `LibraryLock.touch_id` is `on`; rejects with a sentence otherwise, or when the fingerprint is not given. */
  unlockWithTouchId(): Promise<void>;
  /** Settings > Library: lets a fingerprint open the library from now on (asks for one first), or no longer. Answers with how it stands. */
  setTouchId(on: boolean): Promise<TouchId>;
  /** Settings > Library: Lake starts again and the new start sets protection up (`LibraryLock.setting_up`). Rejects with a sentence while Lake is recording or working. */
  beginProtecting(): Promise<void>;
  /** The passphrase chosen for the library. Makes its key and answers with the recovery words to show; nothing is written yet. */
  prepareProtecting(passphrase: string): Promise<RecoveryWords>;
  /** `words` are the recovery words asked back, in order. Locks every file, then opens the library. Wrong words reject with a sentence and change nothing. */
  protectLibrary(words: string[]): Promise<Protected>;
  /** Calls protecting off before anything was locked: the library opens as the plain one it is. */
  cancelProtecting(): Promise<void>;
  /** Settings > Library, the switch turned off: Lake starts again and the new start asks for the passphrase (`LibraryLock.turning_off`). Rejects with a sentence while Lake is recording or working. */
  beginUnprotecting(): Promise<void>;
  /** `secret` is the passphrase or the 24 recovery words: every file is unlocked (`onUnprotecting`) and the library opens as a plain one. Rejects with a sentence when they do not open it; stopped by an error, it can be asked again. */
  unprotectLibrary(secret: string): Promise<Unprotected>;
  /** `unprotectLibrary` after a fingerprint, when `LibraryLock.touch_id` is `on`. */
  unprotectWithTouchId(): Promise<Unprotected>;
  /** Calls it off before anything was unlocked: the library stays protected and locked. Rejects once the unlocking has started. */
  cancelUnprotecting(): Promise<void>;
  /** Settings > Library: `passphrase` opens the protected library from now on. `current` is the passphrase it has or the 24 recovery words; `null` asks for a fingerprint, when `LibraryLock.touch_id` is `on`. The recovery words stay the same. Rejects with a sentence and changes nothing when `current` does not open the library or `passphrase` is too short. */
  changePassphrase(current: string | null, passphrase: string): Promise<void>;
  /** Settings > Library: the 24 recovery words of the protected library, in order. `secret` as `current` of `changePassphrase`. */
  recoveryWords(secret: string | null): Promise<string[]>;
  libraryInfo(): Promise<LibraryInfo>;
  listMemories(limit?: number): Promise<MemorySummary[]>;
  getMemory(id: string): Promise<MemoryDetail>;
  /** The file to play for a memory (a WAV copy of compressed audio); null without audio. */
  playbackAudio(id: string): Promise<string | null>;
  importPaths(paths: string[]): Promise<number>;
  /** Look the microphone up ahead of a click (hover); cheap and silent. */
  primeRecording(): Promise<void>;
  startRecording(): Promise<RecordingStatus>;
  stopRecording(): Promise<RecordingResult>;
  recordingState(): Promise<RecordingStatus>;
  resumeMemory(id: string): Promise<void>;
  /** `since` (RFC 3339): only memories recorded from then on. */
  search(query: string, since?: string | null): Promise<SearchHit[]>;
  /** Keeps a search and the results opened from it on this computer. Noted again with the same `at` as more are opened, it stays one entry. `false`: the person switched that off. */
  noteSearch(at: string, query: string, shown: ShownResult[], opened: OpenedResult[], since?: string | null): Promise<boolean>;
  /** How many deleted memories are in the trash. Each goes for good 30 days after it was deleted. */
  trashCount(): Promise<number>;
  /** Removes everything in the trash for good; returns how many memories went. */
  emptyTrash(): Promise<number>;
  /** How many searches are kept. */
  searchesKept(): Promise<number>;
  /** Forgets every kept search; returns how many there were. */
  clearSearches(): Promise<number>;
  /** Turn a label on or off by hand, or hand it back to Lake with `null`. */
  setLabel(id: string, label: string, on: boolean | null): Promise<Memory>;
  setTitle(id: string, title: string): Promise<Memory>;
  /** Tick a to-do of the memory off (or untick it); `todo` is its text. */
  setDone(id: string, todo: string, done: boolean): Promise<Memory>;
  listRules(): Promise<RuleListing>;
  /** Save a rule made in the builder: a new one (id ""), or a change to one made there. */
  saveRule(rule: SimpleRule): Promise<RuleListing>;
  deleteRule(rule: string): Promise<RuleListing>;
  /** Try a saved rule on a memory: what each step would make and send. Nothing is sent or written. */
  tryRule(memoryId: string, rule: string): Promise<TriedRule>;
  /** Make a label of the person's own; without a colour it takes the one used least. */
  addLabel(name: string, color?: number): Promise<{ id: string; name: string; color: number }>;
  removeLabel(id: string): Promise<void>;
  setRuleOn(rule: string, on: boolean): Promise<RuleListing>;
  /** What rules did, newest first: to one memory, or anywhere (`id` null). */
  ruleActivity(id: string | null, limit: number): Promise<RuleActivity[]>;
  /** Take back what a rule added to a memory. */
  undoRule(id: string, rule: string): Promise<Memory>;
  /** The values a step that waits for a yes would send. */
  stepValues(id: string, rule: string): Promise<StepValue[]>;
  /** Change one of them before the yes. */
  setStepValue(id: string, rule: string, name: string, value: unknown): Promise<StepValue[]>;
  /** Answer a step that asks: send it (and maybe stop asking), do not send it, retry from a step, or say it was done. */
  answerStep(id: string, rule: string, answer: StepAnswer, opts?: { step?: number; stopAsking?: boolean }): Promise<Memory>;
  listPlugins(): Promise<PluginList>;
  /** The prompts the person keeps to start a rule's prompt from, by name. */
  listPrompts(): Promise<SavedPrompt[]>;
  /** Keep a prompt under a name (in place of the one that had it); answers the new list. */
  savePrompt(name: string, text: string): Promise<SavedPrompt[]>;
  removePrompt(name: string): Promise<SavedPrompt[]>;
  listConnections(): Promise<ConnectionStatus[]>;
  /** Try a pasted key (or the kept one) without keeping it. Resolves with what was checked. */
  testConnection(id: string, key: string | null): Promise<string>;
  connectionChoices(id: string, step: string, key: string | null): Promise<ConnectionChoice[]>;
  /** Finish setup. The key is kept in the system keychain only if the service takes it. */
  connect(id: string, key: string | null, settings: Record<string, string>, caps: Record<string, number>): Promise<string>;
  /** Turn a connection off; with `forget`, delete its key too. */
  disconnect(id: string, forget: boolean): Promise<void>;
  /** Open the service's own key page in the browser. */
  openKeyPage(id: string): Promise<void>;
  /** A memory is open: load the sorting model in the background if it was unloaded while idle. */
  warmRouter(): Promise<void>;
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
  updateInfo(): Promise<UpdateInfo>;
  /** Check now; resolves when the check (and any download) is done. */
  updateCheck(): Promise<UpdateInfo>;
  /** Download the version Check now found (phase "available"); it then waits as "ready". */
  updateDownload(): Promise<UpdateInfo>;
  updateSetPrefs(prefs: { auto?: boolean; channel?: UpdateChannel }): Promise<UpdateInfo>;
  /** Install the downloaded update and reopen Lake; rejects with the reason while Lake is busy. */
  updateRestart(): Promise<void>;
  loginItem(): Promise<LoginItem>;
  /** Resolves with what the system now holds; rejects with a sentence for the person. */
  setLoginItem(enabled: boolean): Promise<LoginItem>;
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
  /** Whether a Droplet is plugged in. Looks at the USB bus only: nothing is opened or claimed. */
  devicePresent(): Promise<boolean>;

  // Events
  onStatus(cb: (status: Status) => void): Promise<Unlisten>;
  onProgress(cb: (progress: ProgressEvent) => void): Promise<Unlisten>;
  onRecording(cb: (status: RecordingStatus) => void): Promise<Unlisten>;
  /** How far `protectLibrary` is: files locked so far, of how many. */
  onProtecting(cb: (done: number, of: number) => void): Promise<Unlisten>;
  /** How far `unprotectLibrary` is: files unlocked so far, of how many. */
  onUnprotecting(cb: (done: number, of: number) => void): Promise<Unlisten>;
  onMemoryUpdated(cb: (id: string) => void): Promise<Unlisten>;
  /** A file that was imported is in the library already, as memory `id`; nothing was added. */
  onImportDuplicate(cb: (e: { id: string; name: string }) => void): Promise<Unlisten>;
  onDeviceSync(cb: (e: SyncEvent) => void): Promise<Unlisten>;
  /** A Droplet was plugged in (true) or unplugged (false). */
  onDevicePresent(cb: (present: boolean) => void): Promise<Unlisten>;
  onModelProgress(cb: (progress: ModelProgressEvent) => void): Promise<Unlisten>;
  onModelsChanged(cb: (payload: void) => void): Promise<Unlisten>;
  onDragDrop(cb: (event: DragDropEvent) => void): Promise<Unlisten>;
  onUpdate(cb: (info: UpdateInfo) => void): Promise<Unlisten>;

  // Host helpers
  audioUrl(path: string): string;
  pickAudioFiles(): Promise<string[]>;
  pickFolder(): Promise<string | null>;
}
