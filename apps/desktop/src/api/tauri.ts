// Real implementation of the contract against the Tauri backend.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { mediaUrl, memoryUrl } from "../lib/mediaUrl";
import { strings } from "../strings";
import type {
  Config,
  DeviceState,
  GestureMap,
  KnownVoice,
  PluginList,
  ConnectionChoice,
  ConnectionStatus,
  SavedPrompt,
  TriedRule,
  RuleActivity,
  StepValue,
  RuleListing,
  SyncEvent,
  GestureRule,
  DragDropEvent,
  LakeApi,
  LibraryInfo,
  LibraryLock,
  Protected,
  RecoveryWords,
  TouchId,
  Unprotected,
  Memory,
  MemoryDetail,
  MemorySummary,
  ModelProgressEvent,
  ModelStatus,
  ProgressEvent,
  RecordingResult,
  RecordingStatus,
  SearchHit,
  Status,
  LoginItem,
  UpdateInfo,
} from "./types";

const AUDIO_EXTENSIONS = [
  "wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "oga", "wma", "aiff", "aif", "caf", "amr", "webm", "mp4", "mov", "mkv",
];

/** How `audio_path` and `playback_audio` name the audio of a memory in a protected library. */
const FROM_MEMORY = "memory:";

export const tauriApi: LakeApi = {
  libraryLock: () => invoke<LibraryLock>("library_lock"),
  unlockLibrary: (secret) => invoke<void>("unlock_library", { secret }),
  unlockWithTouchId: () => invoke<void>("unlock_with_touch_id"),
  setTouchId: (on) => invoke<TouchId>("set_touch_id", { on }),
  beginProtecting: () => invoke<void>("begin_protecting"),
  prepareProtecting: (passphrase) => invoke<RecoveryWords>("prepare_protecting", { passphrase }),
  protectLibrary: (words) => invoke<Protected>("protect_library", { words }),
  cancelProtecting: () => invoke<void>("cancel_protecting"),
  beginUnprotecting: () => invoke<void>("begin_unprotecting"),
  unprotectLibrary: (secret) => invoke<Unprotected>("unprotect_library", { secret }),
  unprotectWithTouchId: () => invoke<Unprotected>("unprotect_with_touch_id"),
  changePassphrase: (current, passphrase) => invoke<void>("change_passphrase", { current, passphrase }),
  recoveryWords: (secret) => invoke<string[]>("recovery_words", { secret }),
  cancelUnprotecting: () => invoke<void>("cancel_unprotecting"),
  libraryInfo: () => invoke<LibraryInfo>("library_info"),
  listMemories: (limit) => invoke<MemorySummary[]>("list_memories", { limit }),
  getMemory: (id) => invoke<MemoryDetail>("get_memory", { id }),
  playbackAudio: (id) => invoke<string | null>("playback_audio", { id }),
  importPaths: (paths) => invoke<number>("import_paths", { paths }),
  primeRecording: () => invoke<void>("prime_recording"),
  startRecording: () => invoke<RecordingStatus>("start_recording"),
  stopRecording: () => invoke<RecordingResult>("stop_recording"),
  recordingState: () => invoke<RecordingStatus>("recording_state"),
  resumeMemory: (id) => invoke<void>("resume_memory", { id }),
  search: (query, since) => invoke<SearchHit[]>("search", { query, since: since ?? null }),
  noteSearch: (at, query, shown, opened, since) =>
    invoke<boolean>("note_search", { at, query, shown, opened, since: since ?? null }),
  trashCount: () => invoke<number>("trash_count"),
  emptyTrash: () => invoke<number>("empty_trash"),
  searchesKept: () => invoke<number>("searches_kept"),
  clearSearches: () => invoke<number>("clear_searches"),
  setLabel: (id, label, on) => invoke<Memory>("set_label", { id, label, on }),
  warmRouter: () => invoke<void>("warm_router"),
  setTitle: (id, title) => invoke<Memory>("set_title", { id, title }),
  setDone: (id, todo, done) => invoke<Memory>("set_done", { id, todo, done }),
  listRules: () => invoke<RuleListing>("list_rules"),
  saveRule: (rule) => invoke<RuleListing>("save_rule", { rule }),
  deleteRule: (rule) => invoke<RuleListing>("delete_rule", { rule }),
  tryRule: (id, rule) => invoke<TriedRule>("try_rule", { id, rule }),
  addLabel: (name, color) => invoke("add_label", { name, color: color ?? null }),
  removeLabel: (id) => invoke<void>("remove_label", { id }),
  setRuleOn: (rule, on) => invoke<RuleListing>("set_rule_on", { rule, on }),
  ruleActivity: (id, limit) => invoke<RuleActivity[]>("rule_activity", { id, limit }),
  undoRule: (id, rule) => invoke<Memory>("undo_rule", { id, rule }),
  stepValues: (id, rule) => invoke<StepValue[]>("step_values", { id, rule }),
  setStepValue: (id, rule, name, value) => invoke<StepValue[]>("set_step_value", { id, rule, name, value }),
  answerStep: (id, rule, answer, opts) =>
    invoke<Memory>("answer_step", { id, rule, answer, step: opts?.step ?? null, stopAsking: opts?.stopAsking ?? null }),
  listPlugins: () => invoke<PluginList>("list_plugins"),
  listPrompts: () => invoke<SavedPrompt[]>("list_prompts"),
  savePrompt: (name, text) => invoke<SavedPrompt[]>("save_prompt", { name, text }),
  removePrompt: (name) => invoke<SavedPrompt[]>("remove_prompt", { name }),
  listConnections: () => invoke<ConnectionStatus[]>("list_connections"),
  testConnection: (id, key) => invoke<string>("test_connection", { id, key }),
  connectionChoices: (id, step, key) => invoke<ConnectionChoice[]>("connection_choices", { id, step, key }),
  connect: (id, key, settings, caps) => invoke<string>("connect", { id, key, settings, caps }),
  disconnect: (id, forget) => invoke<void>("disconnect", { id, forget }),
  openKeyPage: (id) => invoke<void>("open_key_page", { id }),
  nameSpeaker: (id, speaker, name) => invoke<MemoryDetail>("name_speaker", { id, speaker, name }),
  knownVoices: () => invoke<KnownVoice[]>("known_voices"),
  renameVoice: (voice, name) => invoke<void>("rename_voice", { voice, name }),
  forgetVoice: (voice) => invoke<void>("forget_voice", { voice }),
  deleteMemory: (id) => invoke<void>("delete_memory", { id }),
  modelsStatus: () => invoke<ModelStatus[]>("models_status"),
  pullModel: (id) => invoke<void>("pull_model", { id }),
  getConfig: () => invoke<Config>("get_config"),
  setConfig: (config) => invoke<Config>("set_config", { config }),
  exportAll: () => invoke<number>("export_all"),
  reindex: () => invoke<number>("reindex"),
  reveal: (path) => invoke<void>("reveal", { path }),
  updateInfo: () => invoke<UpdateInfo>("update_info"),
  updateCheck: () => invoke<UpdateInfo>("update_check"),
  updateDownload: () => invoke<UpdateInfo>("update_download"),
  updateSetPrefs: ({ auto, channel }) => invoke<UpdateInfo>("update_set_prefs", { auto, channel }),
  updateRestart: () => invoke<void>("update_restart"),
  loginItem: () => invoke<LoginItem>("login_item"),
  setLoginItem: (enabled) => invoke<LoginItem>("set_login_item", { enabled }),
  deviceState: () => invoke<DeviceState>("device_state"),
  setGestures: (powerOffTenths: number, rules: GestureRule[]) =>
    invoke<GestureMap>("device_set_gestures", { powerOffTenths, rules }),
  setPreroll: (seconds: number) => invoke<void>("device_set_preroll", { seconds }),
  deviceSync: (deleteAfter: boolean) => invoke<void>("device_sync", { delete: deleteAfter }),
  deviceRelease: () => invoke<void>("device_release"),
  devicePresent: () => invoke<boolean>("device_present"),

  onStatus: (cb) => listen<Status>("lake://status", (e) => cb(e.payload)),
  onProgress: (cb) => listen<ProgressEvent>("lake://progress", (e) => cb(e.payload)),
  onRecording: (cb) => listen<RecordingStatus>("lake://recording", (e) => cb(e.payload)),
  onProtecting: (cb) => listen<[number, number]>("lake://protecting", (e) => cb(e.payload[0], e.payload[1])),
  onUnprotecting: (cb) => listen<[number, number]>("lake://unprotecting", (e) => cb(e.payload[0], e.payload[1])),
  onMemoryUpdated: (cb) => listen<string>("lake://memory-updated", (e) => cb(e.payload ?? "")),
  onImportDuplicate: (cb) => listen<{ id: string; name: string }>("lake://import-duplicate", (e) => cb(e.payload)),
  onDeviceSync: (cb) => listen<SyncEvent>("lake://device-sync", (e) => cb(e.payload)),
  onDevicePresent: (cb) => listen<boolean>("lake://device-present", (e) => cb(e.payload)),
  onModelProgress: (cb) => listen<ModelProgressEvent>("lake://model-progress", (e) => cb(e.payload)),
  onModelsChanged: (cb) => listen<unknown>("lake://models-changed", () => cb()),
  onUpdate: (cb) => listen<UpdateInfo>("lake://update", (e) => cb(e.payload)),
  onDragDrop: (cb) =>
    getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      const ev: DragDropEvent =
        p.type === "enter" ? { type: "enter", paths: p.paths }
        : p.type === "drop" ? { type: "drop", paths: p.paths }
        : p.type === "over" ? { type: "over" }
        : { type: "leave" };
      cb(ev);
    }),

  // a protected library's audio has no file to load: it is asked of the backend by the memory's id.
  // Linux: the backend names its media server here before the page starts (docs/UI-API.md)
  audioUrl: (path) => {
    const base = (window as { __LAKE_MEDIA__?: string }).__LAKE_MEDIA__;
    if (path.startsWith(FROM_MEMORY)) {
      const id = path.slice(FROM_MEMORY.length);
      return base ? memoryUrl(base, id) : convertFileSrc(id, "lake-audio");
    }
    return base ? mediaUrl(base, path) : convertFileSrc(path);
  },
  pickAudioFiles: async () => {
    const picked = await open({
      multiple: true,
      directory: false,
      title: strings.dialog.importTitle,
      filters: [{ name: strings.dialog.audioFilter, extensions: AUDIO_EXTENSIONS }],
    });
    return picked ?? [];
  },
  pickFolder: async () => {
    const picked = await open({ directory: true, multiple: false, title: strings.dialog.folderTitle });
    return picked ?? null;
  },
};
