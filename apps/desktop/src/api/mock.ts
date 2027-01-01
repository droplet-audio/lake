// Browser mock of the contract, used when the UI runs outside Tauri (`pnpm dev`).
// URL switches: `?model=missing` starts with neither the speech nor the sorting model,
// `?empty=1` with an empty library, `?recording=1` mid-recording.
import type {
  Config,
  ConnectionStatus,
  StepValue,
  KnownVoice,
  RuleActivity,
  RuleListing,
  RuleView,
  SimpleAct,
  SimpleCond,
  SpeakerInfo,
  DeviceState,
  DeviceClip,
  GestureMap,
  SyncEvent,
  GestureRule,
  DragDropEvent,
  LakeApi,
  LibraryInfo,
  Memory,
  MemoryDetail,
  MemoryStatus,
  MemorySummary,
  ModelProgressEvent,
  ModelStatus,
  Peaks,
  ProgressEvent,
  RecordingResult,
  RecordingStatus,
  Moment,
  SearchHit,
  LabelScore,
  Segment,
  Status,
  Transcript,
  Unlisten,
  Word,
  LoginItem,
  UpdateInfo,
  UpdatePhase,
  TouchId,
  LibraryLock,
} from "./types";

// ---------- tiny event bus ----------

class Emitter {
  private listeners = new Map<string, Set<(payload: unknown) => void>>();

  on<T>(name: string, cb: (payload: T) => void): Unlisten {
    const set = this.listeners.get(name) ?? new Set();
    const fn = cb as (payload: unknown) => void;
    set.add(fn);
    this.listeners.set(name, set);
    return () => {
      set.delete(fn);
    };
  }

  emit<T>(name: string, payload: T): void {
    this.listeners.get(name)?.forEach((fn) => fn(payload));
  }
}

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/** Deterministic PRNG (mulberry32) so the fake data is stable between reloads. */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

// ---------- default config (mirrors crates/lake-core/src/config.rs) ----------

const defaultConfig = (): Config => ({
  library: { format: 1 },
  models: { transcriber: "parakeet-tdt-0.6b-v3-int8", vad: "silero-vad", router: "multilingual-e5-base", titler: "flan-t5-title", language: "auto", threads: 0, speakers: true },
  export: { enabled: false, path: "", folder: "Lake", template: "obsidian", attach_audio: true },
  hooks: { enabled: true, timeout_seconds: 60 },
  droplet: { auto_sync: true, delete_after_sync: true },
  search: { remember: true },
  audio: { clean: true, remove_hum: true, highpass_hz: 70, merge_mics: true, denoise: true, denoise_max_db: 12 },
});

const modelSpecs = [
  {
    id: "parakeet-tdt-0.6b-v3-int8",
    kind: "asr-transducer",
    name: "NVIDIA Parakeet TDT 0.6B v3 (int8)",
    url: "https://example.invalid/parakeet.tar.bz2",
    sha256: "0".repeat(64),
    size: 487170055,
    license: "CC-BY-4.0",
    languages: ["en", "de", "fr", "es", "it", "nl", "pt", "pl", "sv", "da", "fi", "cs"],
    notes: "Default recogniser. 25 European languages with automatic language detection, word times. About 0.7 GB on disk.",
  },
  {
    id: "whisper-tiny.en",
    kind: "asr-whisper",
    name: "OpenAI Whisper tiny (English, int8)",
    url: "https://example.invalid/whisper-tiny.tar.bz2",
    sha256: "1".repeat(64),
    size: 118071777,
    license: "MIT",
    languages: ["en"],
    notes: "Small and fast, lower accuracy. Used by the test suite.",
  },
  {
    id: "silero-vad",
    kind: "vad",
    name: "Silero VAD",
    url: "https://example.invalid/silero_vad.onnx",
    sha256: "2".repeat(64),
    size: 643854,
    license: "MIT",
    languages: [],
    notes: "Voice activity detection: splits audio into speech regions before recognition.",
  },
  {
    id: "multilingual-e5-base",
    kind: "text-embedder",
    name: "multilingual-e5-base (Microsoft)",
    url: "https://example.invalid/me5b",
    sha256: "3".repeat(64),
    size: 392245722,
    license: "MIT",
    languages: [],
    notes: "Tells conversations and reminders apart from your other memories.",
  },
  {
    id: "pyannote-segmentation-3.0",
    kind: "diarize-segmentation",
    name: "pyannote segmentation 3.0",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2",
    sha256: "",
    size: 6958444,
    license: "MIT",
    languages: [],
    notes: "Speaker labels, step 1: marks who of up to three voices speaks in every 17 ms of a 10 s window, overlaps included. 6 MB.",
  },
  {
    id: "wespeaker-resnet34-lm",
    kind: "diarize-embedding",
    name: "WeSpeaker ResNet34-LM (VoxCeleb)",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx",
    sha256: "",
    size: 26530589,
    license: "CC-BY-4.0",
    languages: [],
    notes: "Speaker labels, step 2: a voice print for each voice, so Lake can tell voices apart and recognise people you have named. 27 MB.",
  },
];

// ---------- labels (mirror crates/lake-core/src/labels.rs and models/router/heads.json) ----------

const LABELS = [
  { id: "memory", name: "Memory", description: "Something you said or heard that is none of the others: a thought, a note, a moment." },
  { id: "conversation", name: "Conversation", description: "You and other people talking, in person or on a call." },
  { id: "reminder", name: "Reminder", description: "Something you told yourself to do: a to-do, an appointment, a deadline, something for a list." },
] as const;
type LabelId = (typeof LABELS)[number]["id"];
type SpecificId = Exclude<LabelId, "memory">;
/** A rule with steps the mock pretends is waiting for a yes. */
/** Claude as the real app declares it, never set up here, so the setup screens can be seen without a key. */
const connections: ConnectionStatus[] = [
  {
    id: "anthropic",
    name: "Claude",
    about: "Lets your rules ask Claude to read a memory and write about it, with a web search when you turn that on.",
    hosts: ["api.anthropic.com"],
    sends: "The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names",
    never: "Audio, voices, other memories, file paths, or your name unless it is in those words",
    costs: "Billed by Anthropic to your own key",
    keeps: "Anthropic keeps requests for up to 30 days",
    caps: [
      { name: "search", label: "questions with a web search a day", default: 20 },
      { name: "plain", label: "questions without a web search a day", default: 200 },
    ],
    on: false,
    has_key: false,
    settings: {},
    setup: [
      { kind: "key", label: "Paste your key", help: "Make a key in the Claude Console, then paste it here. Lake keeps it in this computer's keychain and nowhere else.", page: "https://platform.claude.com/docs/en/get-api-key" },
      { kind: "choose", id: "model", label: "Model", help: "Larger models answer better and cost more.", default: "claude-opus-5-6" },
    ],
    actions: [{ id: "anthropic.ask", title: "Ask Claude", reach: "inside", makes: "document", slow: true }],
    used: [
      { name: "search", label: "questions with a web search a day", cap: 20, today: 0 },
      { name: "plain", label: "questions without a web search a day", cap: 200, today: 0 },
    ],
  },
  {
    id: "openai",
    name: "ChatGPT",
    about: "Lets your rules ask OpenAI's models, the ones behind ChatGPT, to read a memory and write about it, with a web search when you turn that on.",
    hosts: ["api.openai.com"],
    sends: "The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names",
    never: "Audio, voices, other memories, file paths, or your name unless it is in those words",
    costs: "Billed by OpenAI to your own API key, apart from any ChatGPT subscription",
    keeps: "OpenAI keeps requests for up to 30 days to watch for abuse. Lake asks it not to store them as conversations",
    caps: [
      { name: "search", label: "questions with a web search a day", default: 20 },
      { name: "plain", label: "questions without a web search a day", default: 200 },
    ],
    on: false,
    has_key: false,
    settings: {},
    setup: [
      { kind: "key", label: "Paste your key", help: "Make an API key on OpenAI's platform, then paste it here. A ChatGPT subscription does not come with one. Lake keeps it in this computer's keychain and nowhere else.", page: "https://platform.openai.com/api-keys" },
      { kind: "choose", id: "model", label: "Model", help: "Larger models answer better and cost more.", default: "gpt-6.3-astra" },
    ],
    actions: [{ id: "openai.ask", title: "Ask ChatGPT", reach: "inside", makes: "document", slow: true }],
    used: [
      { name: "search", label: "questions with a web search a day", cap: 20, today: 0 },
      { name: "plain", label: "questions without a web search a day", cap: 200, today: 0 },
    ],
  },
];

const prompts = [{ name: "Deal hunt", text: "Find the three best current deals for what I asked about in {{ text }}. Short pick first, then the options with prices and links." }];

const WAITING_RULE = { id: "ideas.send", title: "Ideas go to my workflow" };

const THRESHOLDS: Record<SpecificId, number> = { conversation: 0.67, reminder: 0.66 };

/** Lake's labels with the person's overrides on top, in LABELS order (memory.rs settle_labels). */
function settle(routing: LabelScore[], overrides: Record<string, boolean>, hook: string[]): string[] {
  const on: string[] = LABELS.map((l) => l.id).filter((id) => {
    if (id in overrides) return overrides[id];
    return hook.includes(id) || (id !== "memory" && routing.some((r) => r.label === id && r.on));
  });
  // every sorted memory has a label: a memory when it is nothing else
  const sorted = routing.length > 0 || Object.keys(overrides).length > 0;
  if (on.length === 0 && sorted && overrides.memory !== false) on.push("memory");
  // labels that are not the router's come beside it: from a rule (hook) or set by hand
  const routed: string[] = LABELS.map((l) => l.id);
  for (const id of [...hook, ...Object.keys(overrides).filter((k) => overrides[k])]) {
    if (!routed.includes(id) && overrides[id] !== false && !on.includes(id)) on.push(id);
  }
  return on;
}

// ---------- fake library ----------

interface Line {
  speaker: string | null;
  text: string;
}

interface SeedMemory {
  id: string;
  daysAgo: number;
  hour: number;
  minute: number;
  durationMs: number;
  title: string;
  /** Router scores per label; labels left out score 0.05. `evidence` names the line behind a label. */
  scores?: Partial<Record<SpecificId, number>>;
  evidence?: Partial<Record<SpecificId, number>>;
  overrides?: Partial<Record<LabelId, boolean>>;
  people: string[];
  tags: string[];
  summary: string | null;
  language: string | null;
  sourceKind: "file" | "droplet";
  sourceName: string;
  status: MemoryStatus;
  actions: string[];
  lines: Line[];
  failure?: string;
}

const seeds: SeedMemory[] = [
  {
    id: "m10",
    daysAgo: 0, hour: 14, minute: 30, durationMs: 3 * 60_000 + 41_000,
    title: "voice-memo-0412",
    people: [], tags: [], summary: null, language: null,
    sourceKind: "file", sourceName: "voice-memo-0412.m4a", status: "transcribing", actions: [], lines: [],
  },
  {
    id: "m09",
    daysAgo: 0, hour: 9, minute: 12, durationMs: 14 * 60_000 + 2_000,
    title: "Standup with Anna and Tom",
    scores: { conversation: 0.55, reminder: 0.91 },
    evidence: { reminder: 5 },
    overrides: { conversation: true },
    people: ["Anna", "Tom"], tags: ["rev-a3", "jlcpcb", "soak-test"],
    summary: "Rev A3 boards are back from JLCPCB. Anna checks the mic rotation on the first unit, Tom sets up the soak-test rig before Thursday.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0007.opus", status: "done",
    actions: ["Anna checks the mic rotation on the first A3 board", "Tom sets up the soak-test rig by Thursday", "Order the extra USB-C cables"],
    lines: [
      { speaker: "You", text: "So the plan for the rev A3 boards is to get the first one powered today and look at the mics before we do anything else." },
      { speaker: "Anna", text: "Did the boards actually arrive? The tracking said Monday." },
      { speaker: "You", text: "They came yesterday afternoon, five boards, all assembled. The placement looked right in the preview but I want you to confirm the mic rotation under the scope." },
      { speaker: "Anna", text: "Sure, I can do that this morning. If pin one is where the silk dot is we are fine." },
      { speaker: "Tom", text: "I will set up the soak-test rig this week. The cable pull script from the firmware repo should port over, I need the second USB hub though." },
      { speaker: "You", text: "Order whatever you need. Let us aim for Thursday so we have numbers before the review." },
      { speaker: "Tom", text: "Thursday works. I will also grab a few extra USB-C cables, the old ones are flaky." },
      { speaker: "Anna", text: "One more thing, the reverse-battery FET footprint. I want to double check it against the checker output before we trust the batch." },
      { speaker: "You", text: "Good, do that first. That is everything from me." },
    ],
  },
  {
    id: "m08",
    daysAgo: 0, hour: 11, minute: 40, durationMs: 2 * 60_000 + 17_000,
    title: "Idea: enclosure gasket",
    scores: { conversation: 0.53, reminder: 0.17 },
    evidence: {  },
    people: [], tags: ["enclosure", "gasket"],
    summary: "A moulded silicone gasket between the two shell halves could replace the adhesive ring and make the mic ports easier to seal.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0008.opus", status: "done",
    actions: ["Ask the moulder for a quote on a 0.8 mm silicone gasket"],
    lines: [
      { speaker: null, text: "Okay, idea while walking back. What if the two shell halves close on a moulded silicone gasket instead of the adhesive ring?" },
      { speaker: null, text: "It would make the mic ports easier to seal because the gasket could have the acoustic mesh moulded right into it." },
      { speaker: null, text: "Cost is probably similar at a thousand units. I should ask the moulder for a quote on a zero point eight millimetre part." },
      { speaker: null, text: "The downside is one more part number and we would need a tool. Still, worth a quote." },
    ],
  },
  {
    id: "m07",
    daysAgo: 0, hour: 13, minute: 5, durationMs: 48_000,
    title: "Dentist and groceries",
    scores: { conversation: 0.1, reminder: 0.99 },
    evidence: { reminder: 0 },
    people: [], tags: ["errands"],
    summary: "Book the dentist for next week and pick up coffee, oat milk and batteries on the way home.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0009.opus", status: "done",
    actions: ["Book the dentist for next week", "Buy coffee, oat milk and AA batteries"],
    lines: [
      { speaker: null, text: "Reminder, call the dentist and book something for next week, Tuesday or Wednesday morning." },
      { speaker: null, text: "And on the way home, coffee, oat milk, and the double A batteries for the scale." },
    ],
  },
  {
    id: "m06",
    daysAgo: 1, hour: 16, minute: 5, durationMs: 41 * 60_000 + 12_000,
    title: "Walk with Tom about hiring",
    scores: { conversation: 0.46, reminder: 0.61 },
    evidence: {  },
    overrides: { conversation: true },
    people: ["Tom"], tags: ["hiring"],
    summary: "Tom thinks the next hire should be a firmware engineer rather than a second designer. Agreed to write the role this week and ask Priya for referrals.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0006.opus", status: "done",
    actions: ["Write the firmware role description this week", "Ask Priya for referrals"],
    lines: [
      { speaker: "Tom", text: "Honestly I think the next person should be firmware. We keep blocking on the encoder and the USB stack and neither of us is fast there." },
      { speaker: "You", text: "I was leaning towards a second designer, but you are right that firmware is the long pole right now." },
      { speaker: "Tom", text: "A designer helps in six months. A firmware person helps next week." },
      { speaker: "You", text: "Okay. I will write the role this week. Short, honest, what the device does and what the first ninety days look like." },
      { speaker: "Tom", text: "Ask Priya too, she knows people from her last company who did low-power audio." },
      { speaker: "You", text: "Will do. Let us turn back, it is getting cold." },
    ],
  },
  {
    id: "m05",
    daysAgo: 1, hour: 10, minute: 20, durationMs: 6 * 60_000 + 33_000,
    title: "pcb-supplier-call",
    people: [], tags: [], summary: null, language: null,
    sourceKind: "file", sourceName: "pcb-supplier-call.ogg", status: "failed", actions: [], lines: [],
    failure: "The audio could not be decoded. The file may be damaged or in an unsupported format.",
  },
  {
    id: "m04",
    daysAgo: 3, hour: 18, minute: 40, durationMs: 28 * 60_000 + 50_000,
    title: "Dinner plans with Maya",
    scores: { conversation: 0.86, reminder: 0.3 },
    evidence: {  },
    people: ["Maya"], tags: ["weekend"],
    summary: "Maya suggests the new Georgian place on Saturday; you will book for four at eight and invite Sam.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0005.opus", status: "done",
    actions: ["Book the Georgian restaurant for four on Saturday at eight", "Invite Sam"],
    lines: [
      { speaker: "Maya", text: "Have you tried the new Georgian place by the station? Everyone keeps talking about the khachapuri." },
      { speaker: "You", text: "Not yet. Saturday? I could book for four if Sam and Lena are around." },
      { speaker: "Maya", text: "Eight would be good, they are always packed earlier." },
      { speaker: "You", text: "Eight it is. I will text Sam tonight." },
    ],
  },
  {
    id: "m03",
    daysAgo: 3, hour: 9, minute: 0, durationMs: 52 * 60_000 + 10_000,
    title: "Lecture: room acoustics and small microphones",
    scores: { conversation: 0.49, reminder: 0.11 },
    evidence: {  },
    people: [], tags: ["acoustics", "mems"],
    summary: "A lecture on how room reflections and port geometry shape what a MEMS microphone captures, with a section on wind noise and mesh.",
    language: "en", sourceKind: "file", sourceName: "acoustics-lecture.mp3", status: "done",
    actions: [],
    lines: [
      { speaker: "Speaker", text: "Good morning. Today we look at what actually arrives at a very small microphone in a real room, and why the port in front of it matters as much as the sensor." },
      { speaker: "Speaker", text: "A MEMS capsule behind a one millimetre port behaves like a Helmholtz resonator. Push the resonance above the band you care about and you can equalise the rest." },
      { speaker: "Speaker", text: "Wind is a different problem. It is not sound, it is pressure, and the only real defences are distance, mesh and foam." },
      { speaker: "Speaker", text: "Reflections in a small room arrive within a few milliseconds. Your ear fuses them, a speech recogniser mostly does too, until the room is reverberant." },
      { speaker: "Speaker", text: "Let us take a break and then look at measurements from a wearable prototype." },
    ],
  },
  {
    id: "m02",
    daysAgo: 6, hour: 8, minute: 15, durationMs: 90_000,
    title: "Note: CPL rotations for rev A3",
    scores: { conversation: 0.13, reminder: 0.63 },
    evidence: {  },
    people: [], tags: ["rev-a3", "cpl"],
    summary: "Remember that the pick-and-place rotations are relative to the fab's footprint, not KiCad's; run the checker before sending the files.",
    language: "en", sourceKind: "droplet", sourceName: "droplet-0003.opus", status: "done",
    actions: ["Run the CPL checker before uploading the rev A3 package"],
    lines: [
      { speaker: null, text: "Note to self. The rotations in the pick and place file are relative to the fab's own footprint, not to KiCad's." },
      { speaker: null, text: "Both mics were one eighty degrees off last time, and the module was ninety. Run the checker before uploading anything." },
    ],
  },
  {
    id: "m01",
    daysAgo: 8, hour: 15, minute: 30, durationMs: 12 * 60_000 + 5_000,
    title: "Pricing conversation with Priya",
    scores: { conversation: 0.85, reminder: 0.33 },
    evidence: {  },
    people: ["Priya"], tags: ["pricing"],
    summary: "Priya argues for one price with no subscription; you agree to model a one-off price with optional cloud sync later.",
    language: "en", sourceKind: "file", sourceName: "pricing-call.m4a", status: "done",
    actions: ["Model a one-off price with optional sync", "Send Priya the cost sheet"],
    lines: [
      { speaker: "Priya", text: "If the whole point is that nothing leaves the computer, charging a subscription for it feels wrong." },
      { speaker: "You", text: "Agreed in principle. The question is whether one price covers support for years." },
      { speaker: "Priya", text: "Model it. One-off price, and if you ever add sync, that is the thing people pay monthly for." },
      { speaker: "You", text: "Okay, I will send you the cost sheet and a first version of that model." },
    ],
  },
];

// ---------- synthesis ----------

function dateFor(seed: SeedMemory): Date {
  const d = new Date();
  d.setDate(d.getDate() - seed.daysAgo);
  d.setHours(seed.hour, seed.minute, 0, 0);
  return d;
}

function makeTranscript(seed: SeedMemory, rand: () => number): Transcript | null {
  if (seed.lines.length === 0) return null;
  const n = seed.lines.length;
  const segments: Segment[] = seed.lines.map((line, i) => {
    const words = line.text.split(/\s+/).filter(Boolean);
    const spoken = words.length * (280 + rand() * 90);
    const slot = seed.durationMs / n;
    const start = Math.round(i * slot + Math.min(slot * 0.1, 1500) * rand());
    const end = Math.min(seed.durationMs, Math.round(start + spoken));
    let cursor = start;
    const wordTimes: Word[] = words.map((text) => {
      const len = Math.round(160 + rand() * 260 + text.length * 25);
      const w: Word = { start_ms: cursor, end_ms: Math.min(end, cursor + len), text, confidence: 0.78 + rand() * 0.21 };
      cursor = w.end_ms + Math.round(40 + rand() * 90);
      return w;
    });
    return { start_ms: start, end_ms: end, text: line.text, speaker: line.speaker, words: wordTimes };
  });
  return { schema: 1, engine: "sherpa-onnx", model: "parakeet-tdt-0.6b-v3-int8", language: seed.language, segments };
}

function routeSeed(seed: SeedMemory, transcript: Transcript): LabelScore[] {
  const specific = (Object.keys(THRESHOLDS) as SpecificId[]).map((id) => {
    const score = seed.scores?.[id] ?? 0.05;
    const on = score >= THRESHOLDS[id];
    const line = seed.evidence?.[id];
    const seg = line !== undefined ? transcript.segments[line] : undefined;
    const r: LabelScore = { label: id, score, on };
    if (on && seg) r.evidence = { text: seg.text, start_ms: seg.start_ms };
    return r;
  });
  // memory is what is left (router.rs)
  const top = Math.max(...specific.map((r) => r.score));
  return [{ label: "memory", score: 1 - top, on: specific.every((r) => !r.on) }, ...specific];
}

function makePeaks(seed: SeedMemory, transcript: Transcript | null, rand: () => number): Peaks {
  const buckets = 400;
  const values: [number, number][] = [];
  const spans = transcript?.segments.map((s) => [s.start_ms, s.end_ms] as const) ?? [[0, seed.durationMs] as const];
  let smooth = 0.3;
  for (let i = 0; i < buckets; i++) {
    const t = (i / buckets) * seed.durationMs;
    const speech = spans.some(([a, b]) => t >= a - 300 && t <= b + 300);
    const target = speech ? 0.35 + rand() * 0.55 : 0.03 + rand() * 0.05;
    smooth = smooth * 0.6 + target * 0.4;
    const hi = Math.min(1, smooth * (0.85 + rand() * 0.3));
    const lo = Math.min(1, smooth * (0.85 + rand() * 0.3));
    values.push([-lo, hi]);
  }
  return { buckets, duration_ms: seed.durationMs, values };
}

/** A quiet 8 kHz, 8-bit WAV shaped by the peaks, so the player has something to play. */
function makeWavUrl(peaks: Peaks): string {
  const rate = 8000;
  const samples = Math.floor((peaks.duration_ms / 1000) * rate);
  const buf = new ArrayBuffer(44 + samples);
  const v = new DataView(buf);
  const str = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++) v.setUint8(o + i, s.charCodeAt(i));
  };
  str(0, "RIFF"); v.setUint32(4, 36 + samples, true); str(8, "WAVE");
  str(12, "fmt "); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, rate, true); v.setUint32(28, rate, true); v.setUint16(32, 1, true); v.setUint16(34, 8, true);
  str(36, "data"); v.setUint32(40, samples, true);
  const bytes = new Uint8Array(buf, 44);
  const n = peaks.values.length;
  let phase = 0;
  for (let i = 0; i < samples; i++) {
    const amp = peaks.values[Math.min(n - 1, Math.floor((i / samples) * n))][1] * 0.12;
    phase += 0.09 + Math.random() * 0.02;
    bytes[i] = 128 + Math.round(amp * 127 * Math.sin(phase) * (0.6 + 0.4 * Math.random()));
  }
  return URL.createObjectURL(new Blob([buf], { type: "audio/wav" }));
}

/** The voices the mock "knows"; the seeds' other people start unnamed. */
const mockVoices: KnownVoice[] = [
  { id: "me", name: "Me", me: true, samples: 14 },
  { id: "v-anna", name: "Anna", me: false, samples: 5 },
  { id: "v-priya", name: "Priya", me: false, samples: 2 },
];

/** Speaker labels for a seeded transcript; `truth` is who the seed says spoke. */
function labelSpeakers(t: Transcript | null, truthOf: Map<string, string>): SpeakerInfo[] {
  if (!t) return [];
  const order: string[] = [];
  const talk = new Map<string, number>();
  for (const seg of t.segments) {
    const who = seg.speaker ?? "Speaker";
    if (!order.includes(who)) order.push(who);
    talk.set(who, (talk.get(who) ?? 0) + seg.end_ms - seg.start_ms);
  }
  let n = 0;
  const speakers = order.map<SpeakerInfo>((who, i) => {
    const id = `S${i + 1}`;
    truthOf.set(id, who);
    const base = { id, talk_ms: talk.get(who) ?? 0, confidence: null as number | null };
    if (who === "You") return { ...base, label: "Me", me: true, voice_id: "me", source: "wearer-mics" };
    const known = mockVoices.find((v) => !v.me && v.name === who);
    if (known) return { ...base, label: known.name, me: false, voice_id: known.id, source: "voice", confidence: 0.81 };
    return { ...base, label: `Speaker ${++n}`, me: false, voice_id: null, source: "" };
  });
  for (const seg of t.segments) {
    const i = order.indexOf(seg.speaker ?? "Speaker");
    seg.speaker_id = speakers[i].id;
    seg.speaker = speakers[i].label;
  }
  return speakers;
}

interface Stored {
  memory: Memory;
  summary: MemorySummary;
  transcript: Transcript | null;
  speakers: SpeakerInfo[];
  /** Speaker id -> who the seed says it is (so naming "Tom" once finds Tom elsewhere). */
  truth: Map<string, string>;
  peaks: Peaks | null;
  dir: string;
  failure?: string;
}

function build(seed: SeedMemory, libraryPath: string): Stored {
  const rand = rng(seed.id.charCodeAt(1) * 131 + seed.id.charCodeAt(2));
  const when = dateFor(seed);
  const iso = when.toISOString();
  const day = iso.slice(0, 10).replace(/-/g, "/");
  const dir = `${libraryPath}/${day}/${iso.slice(11, 16).replace(":", "")}-${seed.id}`;
  const transcript = seed.status === "done" ? makeTranscript(seed, rand) : null;
  const peaks = seed.status === "failed" ? null : makePeaks(seed, transcript, rand);
  const routing = transcript ? routeSeed(seed, transcript) : [];
  const stageAt = new Date(when.getTime() + seed.durationMs + 60_000).toISOString();
  const stages: Memory["stages"] = { copy: { state: "done", at: stageAt }, decode: { state: "done", at: stageAt } };
  if (seed.status === "done") {
    stages.transcribe = { state: "done", at: stageAt };
    stages.route = { state: "done", at: stageAt };
    stages.enrich = { state: "done", at: stageAt };
    stages.write = { state: "done", at: stageAt };
  } else if (seed.status === "failed") {
    stages.decode = { state: "failed", at: stageAt, error: seed.failure };
  } else {
    stages.transcribe = { state: "pending", at: stageAt };
  }
  const base = {
    id: seed.id,
    created_at: iso,
    started_at: iso,
    duration_ms: seed.durationMs,
    title: seed.title,
    labels: settle(routing, { ...seed.overrides } as Record<string, boolean>, []),
    tags: seed.tags,
    people: seed.people,
    summary: seed.summary,
    language: seed.language,
  };
  const memory: Memory = {
    ...base,
    schema: 1,
    source: seed.sourceKind === "file"
      ? { kind: "file", original_name: seed.sourceName, original_path: `/Users/you/Downloads/${seed.sourceName}`, file: seed.sourceName }
      : {
          kind: "droplet",
          original_name: seed.sourceName,
          file: seed.sourceName,
          // a clip under a minute is a look-back save; a longer one went on recording after the press
          press_ms: seed.durationMs < 60_000 ? seed.durationMs - 800 : 29_200,
        },
    start_estimated: seed.sourceKind === "file",
    routing,
    label_overrides: { ...seed.overrides } as Record<string, boolean>,
    hook_labels: [],
    // one memory shows what a rule with Add to memory leaves behind
    ...(seed.id === "m08" && {
      additions: [
        {
          id: "01JADDED0000000000000000",
          title: "Silicone gasket: who can mould it",
          text: "Three moulders quote **0.8 mm silicone gaskets** at this volume.\n\n## Pick\n\nProtoLabs is quickest: 12 working days for a first tool.\n\n## Options\n\n| Moulder | Tool from | First parts |\n|---|---|---|\n| **ProtoLabs** | $1,900 | 12 days |\n| Xometry | $1,400 | 20 days |\n| A local shop | by phone | not known |\n\n- **[ProtoLabs quote page](https://www.protolabs.com/services/injection-molding/liquid-silicone-rubber/):** prices by part size\n\n## Assumptions\n\n- A thousand units in the first run.",
          at: new Date(Date.now() - 3600_000).toISOString(),
          by: "claude",
        },
        {
          id: "01JADDED0000000000000001",
          title: "Second opinion on the gasket",
          text: "The plan holds. Two things to check before ordering a tool:\n\n1. Shore hardness: 40A seals better, 60A keeps its shape.\n2. Whether the mesh can be moulded in, or has to be glued after.",
          at: new Date(Date.now() - 3000_000).toISOString(),
          by: "chatgpt",
        },
      ],
    }),
    actions: seed.actions,
    // as the rule Lake starts with does: a reminder without to-dos shows itself
    needs: base.labels.includes("reminder") && seed.actions.length === 0 && seed.status === "done"
      ? [{ text: seed.title, by: "rule:default.reminders", at: stageAt }]
      // a rule with steps that waits for a yes before it sends, so the card can be seen
      : seed.title.startsWith("Idea") && seed.status === "done"
      ? [{ text: `${WAITING_RULE.title} is ready to send step 2 (web.send). Check what it sends first`, by: `rule:${WAITING_RULE.id}`, at: stageAt, ask: { kind: "approve", rule: WAITING_RULE.id, step: 2, reach: "others" } }]
      : undefined,
    consent: seed.sourceKind === "droplet" ? "announced" : "unknown",
    stages,
    provenance: {
      lake_version: "0.0.1",
      transcriber: seed.status === "done" ? "sherpa-onnx" : undefined,
      transcriber_model: seed.status === "done" ? "parakeet-tdt-0.6b-v3-int8" : undefined,
      router: routing.length ? "e5-router-v2" : undefined,
      route_ms: routing.length ? 60 + Math.round(seed.durationMs / 4000) : undefined,
      transcribe_seconds: seed.status === "done" ? Math.round(seed.durationMs / 1000 / 11) : undefined,
    },
    exports: [],
    extra: {},
  };
  const summary: MemorySummary = {
    ...base,
    dir,
    when: iso,
    source_kind: seed.sourceKind,
    source_name: seed.sourceName,
    status: seed.status,
    added_by: seed.id === "m08" ? ["claude", "chatgpt"] : [],
  };
  const truth = new Map<string, string>();
  const speakers = labelSpeakers(transcript, truth);
  if (transcript) stages.speakers = { state: "done", at: stageAt };
  return { memory, summary, transcript, peaks, speakers, truth, dir, failure: seed.failure };
}

// ---------- the mock ----------

// ---------- a Droplet on "USB" ----------
// `?droplet=none` starts unplugged, `?droplet=old` with firmware that has no gesture map.

const delay = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** `onClip`: a clip the sync copied, to be brought into the library as the app's import does. */
function mockDroplet(params: URLSearchParams, bus: Emitter, onClip: (clip: DeviceClip) => void) {
  const mode = params.get("droplet");
  let rules: GestureRule[] = [
    { gesture: { kind: "click", count: 1 }, when: "always", effects: ["toggle"] },
    { gesture: { kind: "click", count: 2 }, when: "idle", effects: ["clip"] },
    { gesture: { kind: "click", count: 2 }, when: "recording", effects: ["stop"] },
    { gesture: { kind: "hold", tenths: 12 }, when: "always", effects: ["preroll_toggle"] },
  ];
  let powerOff = 40;
  let prerollS = 30;
  const now = Math.floor(Date.now() / 1000);
  let clips: DeviceClip[] = [
    // recorded nine days ago and left on the Droplet: it lands far down the Timeline
    [41, 9 * 86_400 + 3 * 3600 + 120, 95_000],
    [42, 2 * 3600 + 300, 31_000],
    [43, 47 * 60, 412_000],
    [44, 12 * 60, 30_500],
    [45, 4 * 60, 61_000],
  ].map(([id, ago, ms]) => ({
    id, start: now - ago, duration_ms: ms, bytes: ms * 10, flags: 0, open: false, time_approx: false, synced: false,
  }));
  let syncing = false;
  const limits = { max_rules: 5, max_clicks: 8, hold_min_tenths: 11, power_off_min_tenths: 30, power_off_max_tenths: 60, countdown_tenths: 15 };
  const map = (): GestureMap => ({ power_off_tenths: powerOff, rules: structuredClone(rules), ...limits });
  const state = async (): Promise<DeviceState> => {
    await delay(120);
    if (mode === "none") return { connected: false, serial: null, hello: null, status: null, gestures: null, gestures_error: null, clips: [], error: null };
    return {
      connected: true,
      serial: "2CE413F1A9BF090D",
      hello: { protocol: 1, firmware: mode === "old" ? "0.6.2" : "0.7.0", free_bytes: 400e6, clips: 23, time_valid: true },
      status: {
        recording: false,
        error: false,
        preroll_on: true,
        usb_power: true,
        charging: true,
        battery_mv: 3964,
        battery_color: 3,
        preroll_s: prerollS,
        preroll_min_s: 5,
        preroll_max_s: mode === "sram" ? 30 : 820,
        led_pct: 40,
        free_s: 6 * 3600 + 1200,
      },
      gestures: mode === "old" ? null : map(),
      gestures_error: mode === "old" ? "this Droplet's firmware is too old for that; update it first" : null,
      clips: structuredClone(clips),
      error: null,
    };
  };
  const set = async (off: number, next: GestureRule[]): Promise<GestureMap> => {
    await delay(400);
    if (mode === "none") throw "no Droplet is connected";
    powerOff = off;
    rules = structuredClone(next);
    return map();
  };
  const setPreroll = async (seconds: number) => {
    await delay(200);
    if (seconds < 5 || seconds > (mode === "sram" ? 30 : 820)) throw "the Droplet refused it (status -22)";
    prerollS = seconds;
  };
  const sync = async (deleteAfter: boolean) => {
    if (syncing) throw "a sync is already running";
    syncing = true;
    const todo = clips.filter((c) => !c.open && !c.synced);
    void (async () => {
      let deleted = 0;
      for (const [i, c] of todo.entries()) {
        for (let b = 0; b <= c.bytes; b += Math.ceil(c.bytes / 4)) {
          bus.emit<SyncEvent>("lake://device-sync", { state: "running", index: i + 1, total: todo.length, bytes: b, clip_bytes: c.bytes });
          await delay(150);
        }
        if (deleteAfter) {
          clips = clips.filter((x) => x.id !== c.id);
          deleted++;
        } else c.synced = true;
        onClip(c);
      }
      syncing = false;
      bus.emit<SyncEvent>("lake://device-sync", { state: "done", imported: todo.length, deleted, kept: todo.length - deleted, errors: [] });
    })();
  };
  return { state, set, setPreroll, sync };
}

/** What opens the mock's protected library (`?library=locked`). */
export const MOCK_PASSPHRASE = "correct horse battery";
/** The recovery words the mock shows (`?library=protect`); it asks back words 3, 11 and 20. */
export const MOCK_RECOVERY_WORDS = [
  "abandon", "ability", "able", "about", "above", "absent", "absorb", "abstract", "absurd", "abuse", "access", "accident",
  "account", "accuse", "achieve", "acid", "acoustic", "acquire", "across", "act", "action", "actor", "actress", "actual",
] as const;

export function createMockApi(): LakeApi {
  const bus = new Emitter();
  const libraryPath = "/Users/you/Lake";
  let config = defaultConfig();
  let searchesKept = 0;
  // two deleted memories, so the mock shows the row in use
  let trashed = 2;
  let lastNoted = "";
  const params = new URLSearchParams(window.location.search);
  const installed = new Set(modelSpecs.map((m) => m.id));
  if (params.get("model") === "missing") {
    installed.delete(config.models.transcriber);
    installed.delete(config.models.router);
  }

  // set once the store and the mock pipeline below exist
  let importClip: (clip: DeviceClip) => void = () => {};
  const droplet = mockDroplet(params, bus, (clip) => importClip(clip));
  const store = new Map<string, Stored>();
  // Rules, as the two Lake starts with would have run over the mock memories.
  const rulesOff = new Set<string>();
  const undone = new Set<string>();
  const ownLabels: { id: string; name: string; description: string; color: number; own: boolean }[] = [];
  const builtIn = (id: string, title: string, cond: string, conds: SimpleCond[], then: SimpleAct[]): Omit<RuleView, "on" | "ran_week" | "last_ran"> => ({
    id, title, cond, file: "built in", editable: false,
    when: conds.some((c) => c.field === "labels") ? ["memory.ready", "memory.changed"] : ["memory.ready"],
    then: then.map((a) => ({ action: a.action, title: null })),
    simple: { id, title, groups: conds.length ? [conds] : [], then },
  });
  const mockRules = [
    builtIn("default.remind-me", "\"Remind me\" is labelled Reminder", 'text any_of ["remind me", "set a reminder", "don\'t let me forget"]',
      [{ field: "text", op: "any_of", values: ["remind me", "set a reminder", "don't let me forget"] }], [{ action: "label.add", args: { label: "reminder" } }]),
    builtIn("default.reminders", "Reminders show in Needs you", 'labels has "reminder"',
      [{ field: "labels", op: "has", values: ["reminder"] }], [{ action: "needs-you.add", args: {} }]),
  ];
  const MOCK_RULES = mockRules;
  const ruleRuns = (): RuleActivity[] =>
    [...store.values()]
      .flatMap(({ memory: m }): RuleActivity[] => {
        const ran = (rule: string, ...did: [action: string, note: string][]): RuleActivity => ({
          at: m.created_at, memory_id: m.id, memory_title: m.title, rule,
          rule_title: MOCK_RULES.find((r) => r.id === rule)?.title ?? "",
          did: did.map(([action, note], i) => ({ step: i + 1, action, ok: true, note })),
          undone: undone.has(`${m.id}/${rule}`), can_undo: !undone.has(`${m.id}/${rule}`),
        });
        return [
          ...(m.needs?.length || undone.has(`${m.id}/default.reminders`)
            ? [ran("default.reminders", ["needs-you.add", `showed "${m.title}" in Needs you`])] : []),
        ];
      })
      .sort((a, b) => b.at.localeCompare(a.at));
  const ruleListing = (): RuleListing => {
    const week = new Date(Date.now() - 7 * 86_400_000).toISOString();
    return {
      folder: `${libraryPath}/rules`,
      problems: [],
      rules: MOCK_RULES.map((r) => {
        const runs = ruleRuns().filter((a) => a.rule === r.id);
        return { ...r, on: !rulesOff.has(r.id), ran_week: runs.filter((a) => a.at >= week).length, last_ran: runs[0]?.at ?? null };
      }),
    };
  };
  // `?empty=1` starts with no memories; `?recording=1` starts mid-take.
  if (params.get("empty") !== "1") for (const s of seeds) store.set(s.id, build(s, libraryPath));
  const audioUrls = new Map<string, string>();
  let nextId = 11;
  let queued = 0;

  // Updates. `?update=ask` asks on first launch, `ready` has 0.1.1 downloaded,
  // `rollback` has a rollback downloaded, `offline` fails every check,
  // `dev` is a build that cannot update itself, `found` is a background check
  // that finds 0.1.1 two seconds in and downloads it slowly (the update
  // pop-up), `found-fails` is the same with a download that breaks half way.
  // ?login=on starts with the switch on, ?login=dev hides it (a developer build), ?login=fail refuses a change
  const loginMode = params.get("login") ?? "";
  let loginItem: LoginItem = { supported: loginMode !== "dev", enabled: loginMode === "on" };
  const updateMode = params.get("update") ?? "";
  let update: UpdateInfo = {
    supported: updateMode !== "dev",
    reason: updateMode === "dev" ? "This is a developer build of Lake, so it doesn't update itself." : null,
    current: "0.1.0",
    channel: "stable",
    auto: updateMode === "ask" ? null : true,
    consent: updateMode === "ask" ? "ask" : "on",
    feed_host: "dropletaudio.com",
    last_checked: updateMode === "ready" || updateMode === "rollback" ? new Date(Date.now() - 3_600_000).toISOString() : null,
    phase:
      updateMode === "ready"
        ? { state: "ready", version: "0.1.1", notes: "- Recordings start faster.\n- Fixed a crash when a file name had an emoji.", rollback: false }
        : updateMode === "rollback"
          ? { state: "ready", version: "0.0.9", notes: "", rollback: true }
          : { state: "idle" },
  };
  const setUpdate = (patch: Partial<UpdateInfo>) => {
    update = { ...update, ...patch };
    bus.emit("lake://update", update);
  };
  const setPhase = (phase: UpdatePhase) => setUpdate({ phase });
  let checking: Promise<UpdateInfo> | null = null;
  const releaseNotes = "- Recordings start faster.\n- Fixed a crash when a file name had an emoji.";
  // look: Check now (say what is there); otherwise download it
  const runCheck = async (look: boolean): Promise<UpdateInfo> => {
    if (!update.supported) {
      setPhase({ state: "error", message: update.reason ?? "" });
      return update;
    }
    if (look) setPhase({ state: "checking" });
    await sleep(look ? 700 : 200);
    if (updateMode === "offline") {
      setPhase({ state: "error", message: "Couldn't reach the update server. Lake will try again later." });
      return update;
    }
    const next = update.channel === "beta" ? "0.2.0-beta.1" : "0.1.1";
    update.last_checked = new Date().toISOString();
    if (update.phase.state === "ready" && update.phase.version === next) {
      setPhase(update.phase);
      return update;
    }
    if (look) {
      setPhase({ state: "available", version: next, notes: releaseNotes, rollback: false });
      return update;
    }
    const total = 24_800_000;
    for (let done = 0; done < total; done += 1_900_000) {
      setPhase({ state: "downloading", version: next, done, total });
      await sleep(90);
    }
    setPhase({ state: "ready", version: next, notes: releaseNotes, rollback: false });
    return update;
  };

  if (updateMode === "found" || updateMode === "found-fails") {
    void (async () => {
      await sleep(2000);
      const total = 24_800_000;
      for (let done = 0; done < total; done += 400_000) {
        if (updateMode === "found-fails" && done > total / 2) {
          setPhase({ state: "error", message: "The download stopped before it finished. Lake will try again later." });
          return;
        }
        setPhase({ state: "downloading", version: "0.1.1", done, total });
        await sleep(120);
      }
      setPhase({ state: "ready", version: "0.1.1", notes: releaseNotes, rollback: false });
    })();
  }

  const check = (look: boolean) => {
    checking ??= runCheck(look).finally(() => {
      checking = null;
    });
    return checking;
  };

  let status: Status = installed.has(config.models.transcriber)
    ? { state: "ready" }
    : { state: "attention", message: "The speech model is not installed yet.", action: "download-model" };

  const setStatus = (s: Status) => {
    status = s;
    bus.emit("lake://status", s);
  };
  const touched = (id: string) => bus.emit("lake://memory-updated", id);
  const waiting = new Map<string, StepValue[]>();
  const waitingValues = (id: string): StepValue[] => {
    if (!waiting.has(id)) {
      waiting.set(id, [
        { name: "url", value: "https://hooks.example.com/lake", by: "rule" },
        { name: "title", value: get(id).memory.title, by: "memory" },
        { name: "part", value: "0.8 mm silicone gasket", by: "claude", source: "A moulded silicone gasket, 0.8 mm, between the two shell halves." },
        { name: "quantity", value: 500, by: "claude", source: "Ask for a quote on 500 pieces." },
      ]);
    }
    return waiting.get(id)!;
  };

  const sorted = () =>
    [...store.values()].map((s) => s.summary).sort((a, b) => (a.when < b.when ? 1 : a.when > b.when ? -1 : 0));

  const get = (id: string): Stored => {
    const s = store.get(id);
    if (!s) throw `No memory with id ${id}`;
    return s;
  };

  const updateSummary = (s: Stored, patch: Partial<MemorySummary>) => {
    s.summary = { ...s.summary, ...patch };
  };

  /** Simulates the pipeline for one memory: transcribing -> labelling -> done. */
  async function run(s: Stored): Promise<void> {
    const id = s.memory.id;
    const progress = (stage: string, fraction: number, message: string) => {
      const p: ProgressEvent = { memory_id: id, stage, fraction, message };
      bus.emit("lake://progress", p);
      setStatus({ state: "working", queued, memory_id: id, stage, fraction, message });
    };
    updateSummary(s, { status: "transcribing" });
    s.memory.stages = { copy: { state: "done", at: new Date().toISOString() } };
    touched(id);
    progress("decode", 0, "Reading audio");
    await sleep(500);
    for (let f = 0; f <= 1; f += 0.1) {
      progress("transcribe", f, "Transcribing");
      await sleep(260);
    }
    const seed = seeds.find((x) => x.id === "m07")!;
    const rand = rng(nextId * 7919);
    s.transcript = makeTranscript({ ...seed, durationMs: s.memory.duration_ms }, rand);
    s.truth = new Map();
    s.speakers = labelSpeakers(s.transcript, s.truth);
    s.peaks = makePeaks({ ...seed, durationMs: s.memory.duration_ms }, s.transcript, rand);
    updateSummary(s, { status: "labelling", language: "en" });
    s.memory.language = "en";
    touched(id);
    progress("route", 0, "Sorting");
    await sleep(120);
    const routing = routeSeed(seed, s.transcript!);
    const labels = settle(routing, s.memory.label_overrides, []);
    progress("enrich", 0, "Labelling");
    await sleep(700);
    const title = `Reminder about the dentist`;
    Object.assign(s.memory, {
      title,
      labels,
      routing,
      summary: seed.summary,
      actions: seed.actions,
      people: [],
      tags: ["errands"],
      provenance: { ...s.memory.provenance, transcriber: "sherpa-onnx", transcriber_model: config.models.transcriber, router: "e5-router-v2", route_ms: 64, transcribe_seconds: 3 },
    } satisfies Partial<Memory>);
    s.memory.stages = {
      copy: { state: "done", at: new Date().toISOString() },
      decode: { state: "done", at: new Date().toISOString() },
      transcribe: { state: "done", at: new Date().toISOString() },
      route: { state: "done", at: new Date().toISOString() },
      enrich: { state: "done", at: new Date().toISOString() },
      write: { state: "done", at: new Date().toISOString() },
    };
    updateSummary(s, { status: "done", title, labels, summary: seed.summary, tags: ["errands"] });
    progress("hooks", 1, "Done");
    touched(id);
  }

  let pipeline: Promise<void> = Promise.resolve();
  const enqueue = (s: Stored) => {
    queued += 1;
    setStatus({ state: "working", queued, memory_id: null, stage: "queued", fraction: 0, message: `${queued} to import` });
    pipeline = pipeline
      .then(() => run(s))
      .catch(() => undefined)
      .then(() => {
        queued -= 1;
        if (queued === 0) setStatus({ state: "ready" });
      });
  };


  // HTML5 drag events stand in for Tauri's; dropped files are "imported" by name.
  const dragHandlers = (cb: (e: DragDropEvent) => void): Unlisten => {
    let depth = 0;
    const enter = (e: DragEvent) => {
      e.preventDefault();
      depth += 1;
      if (depth === 1) cb({ type: "enter", paths: [] });
    };
    const over = (e: DragEvent) => {
      e.preventDefault();
      cb({ type: "over" });
    };
    const leave = () => {
      depth = Math.max(0, depth - 1);
      if (depth === 0) cb({ type: "leave" });
    };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      depth = 0;
      const paths = Array.from(e.dataTransfer?.files ?? []).map((f) => `/Users/you/Desktop/${f.name}`);
      cb({ type: "drop", paths });
    };
    window.addEventListener("dragenter", enter);
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragenter", enter);
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  };

  // A pretend microphone: a ticking clock and a wandering level meter.
  let recording: RecordingStatus = { state: "idle" };
  let recordTimer = 0;
  const startRecording = (): RecordingStatus => {
    if (recording.state !== "idle") return recording;
    recording = { state: "starting" };
    bus.emit("lake://recording", recording);
    // the microphone takes a moment to open
    window.setTimeout(() => {
      if (recording.state !== "starting") return;
      const startedAt = Date.now();
      recording = { state: "recording", started_at: new Date(startedAt).toISOString(), elapsed_ms: 0, level: 0, device: "Built-in Microphone" };
      bus.emit("lake://recording", recording);
      recordTimer = window.setInterval(() => {
        if (recording.state !== "recording") return;
        const t = (Date.now() - startedAt) / 1000;
        const talking = Math.sin(t * 0.9) > -0.3;
        const level = talking ? 0.03 + 0.15 * Math.abs(Math.sin(t * 9.1)) * (0.5 + 0.5 * Math.abs(Math.sin(t * 2.3))) : 0.004;
        recording = { ...recording, elapsed_ms: Date.now() - startedAt, level };
        bus.emit("lake://recording", recording);
      }, 100);
    }, 350);
    return recording;
  };
  const stopRecording = (): RecordingResult => {
    if (recording.state === "idle") throw "Nothing is being recorded";
    window.clearInterval(recordTimer);
    const duration_ms = recording.state === "recording" ? recording.elapsed_ms : 0;
    recording = { state: "idle" };
    bus.emit("lake://recording", recording);
    if (duration_ms < 500) return { duration_ms, imported: false };
    const now = new Date();
    const stamp = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")} ${String(now.getHours()).padStart(2, "0")}.${String(now.getMinutes()).padStart(2, "0")}.${String(now.getSeconds()).padStart(2, "0")}`;
    const name = `Recording ${stamp}.wav`;
    const id = `m${String(nextId++).padStart(2, "0")}`;
    const seed: SeedMemory = {
      id, daysAgo: 0, hour: now.getHours(), minute: now.getMinutes(), durationMs: duration_ms,
      title: name.replace(/\.wav$/, ""), people: [], tags: [],
      summary: null, language: null, sourceKind: "file", sourceName: name, status: "transcribing", actions: [], lines: [],
    };
    const stored = build(seed, libraryPath);
    stored.peaks = null;
    store.set(id, stored);
    enqueue(stored);
    touched("");
    return { duration_ms, imported: true };
  };

  if (params.get("recording") === "1") {
    startRecording();
    // pre-fill a second of levels so a screenshot shows the waveform
    window.setTimeout(() => {
      for (let i = 0; i < 30; i++) bus.emit("lake://recording", { ...recording, level: 0.02 + 0.1 * Math.abs(Math.sin(i * 0.7)) });
    }, 400);
  }

  const info = (): LibraryInfo => {
    const labels = [...LABELS.map((l) => ({ ...l, color: 0, own: false })), ...ownLabels].map((l) => ({
      ...l,
      count: [...store.values()].filter((s) => s.summary.labels.includes(l.id)).length,
    }));
    return { path: libraryPath, count: store.size, labels, config: structuredClone(config), status, version: "0.0.1 (browser mock)" };
  };

  const detailOf = (s: Stored): MemoryDetail => {
    let audio_path: string | null = null;
    if (s.peaks) {
      audio_path = `${s.dir}/${s.summary.source_name ?? "audio.opus"}`;
      if (!audioUrls.has(audio_path)) audioUrls.set(audio_path, makeWavUrl(s.peaks));
    }
    const detail: MemoryDetail = {
      memory: structuredClone(s.memory),
      transcript: s.transcript ? structuredClone(s.transcript) : null,
      speakers: structuredClone(s.speakers),
      peaks: s.peaks ? structuredClone(s.peaks) : null,
      audio_path,
      note: `# ${s.memory.title}\n\n${s.memory.summary ?? ""}`,
      dir: s.dir,
    };
    return detail;
  };

  // `?library=locked`: a protected library, shut until its passphrase is typed
  // `?library=protect`: a plain one that was asked to be protected in Settings
  // `?library=unprotect`: a protected one whose protection was switched off in Settings
  // `?library=unfinished`: a protected one whose unlocking was cut off
  // `?library=halfway`: one whose protecting was cut off
  const asked = params.get("library");
  let protectedLibrary = asked === "locked" || asked === "unprotect" || asked === "unfinished" || asked === "halfway";
  let halfway = asked === "halfway";
  const finishProtecting = async () => {
    if (!halfway) return;
    const files = store.size * 6;
    for (let done = 1; done <= files; done++) {
      await new Promise((r) => setTimeout(r, 40));
      bus.emit("lake://protecting", [done, files]);
    }
    halfway = false;
  };
  let locked = protectedLibrary;
  let settingUp = asked === "protect";
  let turningOff: LibraryLock["turning_off"] = asked === "unprotect" ? "asked" : asked === "unfinished" ? "unfinished" : null;
  const unprotect = async () => {
    const files = store.size * 6;
    for (let done = 1; done <= files; done++) {
      await new Promise((r) => setTimeout(r, 40));
      bus.emit("lake://unprotecting", [done, files]);
    }
    protectedLibrary = false;
    locked = false;
    turningOff = null;
    return { files, bytes: files * 400_000, left: 0 };
  };
  let chosen = false;
  /** What opens the mock library now: `changePassphrase` sets another. */
  let passphraseNow = MOCK_PASSPHRASE;
  // `?touchid=on` or `off`: a computer with a fingerprint reader; `notnow`: one whose reader cannot be used
  let touchId: TouchId = params.get("touchid") === "on" ? "on" : params.get("touchid") === "off" ? "off" : "unavailable";
  const touchIdWhy = params.get("touchid") === "notnow" ? "Biometry is not available on this device." : null;

  // A synced clip becomes a memory dated by when it was recorded, imported now.
  importClip = (clip) => {
    const at = new Date(clip.start * 1000);
    const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const id = `m${String(nextId++).padStart(2, "0")}`;
    const name = `Droplet clip ${clip.id}`;
    const seed: SeedMemory = {
      id, daysAgo: Math.round((midnight(new Date()) - midnight(at)) / 86_400_000), hour: at.getHours(), minute: at.getMinutes(),
      durationMs: clip.duration_ms,
      title: name, people: [], tags: [],
      summary: null, language: null, sourceKind: "droplet", sourceName: `${name}.flac`, status: "transcribing", actions: [], lines: [],
    };
    const stored = build(seed, libraryPath);
    stored.peaks = null;
    stored.memory.created_at = stored.summary.created_at = new Date().toISOString();
    store.set(id, stored);
    enqueue(stored);
    touched("");
  };

  return {
    libraryLock: async () => ({
      path: libraryPath,
      protected: protectedLibrary,
      locked,
      unfinished: halfway,
      setting_up: settingUp,
      turning_off: turningOff,
      can_protect: !protectedLibrary,
      touch_id: protectedLibrary ? touchId : "unavailable",
      touch_id_why: protectedLibrary ? touchIdWhy : null,
    }),
    unlockWithTouchId: async () => {
      // the system's own prompt, and the finger
      await new Promise((r) => setTimeout(r, 700));
      if (touchId !== "on") throw "Touch ID is not set up for this library on this computer. Type the passphrase.";
      await finishProtecting();
      locked = false;
    },
    setTouchId: async (on) => {
      if (touchId === "unavailable") throw "This computer has no fingerprint check that Lake can use.";
      await new Promise((r) => setTimeout(r, on ? 700 : 100));
      touchId = on ? "on" : "off";
      return touchId;
    },
    beginProtecting: async () => {
      if (status.state !== "ready") throw "Lake is still working on your recordings. Try again when it is done.";
      // the app starts again; the mock loads the page again
      const url = new URL(window.location.href);
      url.searchParams.set("library", "protect");
      window.location.assign(url);
    },
    prepareProtecting: async (passphrase) => {
      await new Promise((r) => setTimeout(r, 900));
      if ([...passphrase].length < 8) throw "A passphrase needs at least 8 characters.";
      chosen = true;
      return { words: [...MOCK_RECOVERY_WORDS], ask: [2, 10, 19] };
    },
    protectLibrary: async (words) => {
      if (!chosen) throw "Choose a passphrase first.";
      const right = [2, 10, 19].every((n, i) => words[i]?.trim().toLowerCase() === MOCK_RECOVERY_WORDS[n]);
      if (words.length !== 3 || !right) {
        throw "Those are not the words Lake asked for. Nothing was changed: check the paper and type them again.";
      }
      const files = store.size * 6;
      for (let done = 1; done <= files; done++) {
        await new Promise((r) => setTimeout(r, 40));
        bus.emit("lake://protecting", [done, files]);
      }
      protectedLibrary = true;
      settingUp = false;
      return { files, bytes: files * 400_000, left: 0 };
    },
    cancelProtecting: async () => {
      settingUp = false;
    },
    beginUnprotecting: async () => {
      if (status.state !== "ready") throw "Lake is still working on your recordings. Try again when it is done.";
      // the app starts again; the mock loads the page again
      const url = new URL(window.location.href);
      url.searchParams.set("library", "unprotect");
      window.location.assign(url);
    },
    unprotectLibrary: async (secret) => {
      await new Promise((r) => setTimeout(r, 900));
      if (secret !== passphraseNow) throw "That does not open this library. Check the passphrase, or type the 24 recovery words.";
      return unprotect();
    },
    unprotectWithTouchId: async () => {
      await new Promise((r) => setTimeout(r, 700));
      if (touchId !== "on") throw "Touch ID is not set up for this library on this computer. Type the passphrase.";
      return unprotect();
    },
    changePassphrase: async (current, passphrase) => {
      await new Promise((r) => setTimeout(r, 900));
      if (current === null ? touchId !== "on" : current !== passphraseNow && current !== MOCK_RECOVERY_WORDS.join(" ")) {
        throw "That does not open this library. Check the passphrase, or type the 24 recovery words.";
      }
      if ([...passphrase].length < 8) throw "A passphrase needs at least 8 characters.";
      passphraseNow = passphrase;
    },
    recoveryWords: async (secret) => {
      await new Promise((r) => setTimeout(r, 900));
      if (secret === null ? touchId !== "on" : secret !== passphraseNow && secret !== MOCK_RECOVERY_WORDS.join(" ")) {
        throw "That does not open this library. Check the passphrase, or type the 24 recovery words.";
      }
      return [...MOCK_RECOVERY_WORDS];
    },
    cancelUnprotecting: async () => {
      if (turningOff === "unfinished") throw "Turning protection off was started and has to be finished before the library opens.";
      turningOff = null;
    },
    unlockLibrary: async (secret) => {
      // checking a passphrase takes about a second by design
      await new Promise((r) => setTimeout(r, 900));
      if (secret !== passphraseNow) throw "That does not open this library. Check the passphrase, or type the 24 recovery words.";
      await finishProtecting();
      locked = false;
    },
    libraryInfo: async () => info(),
    listMemories: async (limit) => sorted().slice(0, limit ?? 500),
    getMemory: async (id) => detailOf(get(id)),
    playbackAudio: async (id) => detailOf(get(id)).audio_path,
    importPaths: async (paths) => {
      if (!installed.has(config.models.transcriber)) throw "The speech model is not installed yet.";
      for (const p of paths) {
        const name = p.split(/[\\/]/).pop() ?? "recording";
        const id = `m${String(nextId++).padStart(2, "0")}`;
        const stem = name.replace(/\.[^.]+$/, "");
        const seed: SeedMemory = {
          id, daysAgo: 0, hour: new Date().getHours(), minute: new Date().getMinutes(),
          durationMs: 48_000 + Math.round(Math.random() * 90_000),
          title: stem, people: [], tags: [],
          summary: null, language: null, sourceKind: "file", sourceName: name, status: "transcribing", actions: [], lines: [],
        };
        const stored = build(seed, libraryPath);
        stored.peaks = null;
        store.set(id, stored);
        enqueue(stored);
      }
      touched("");
      return paths.length;
    },
    primeRecording: async () => {},
    startRecording: async () => startRecording(),
    stopRecording: async () => stopRecording(),
    recordingState: async () => recording,
    resumeMemory: async (id) => {
      const s = get(id);
      s.failure = undefined;
      enqueue(s);
    },
    search: async (query, since) => {
      // A stand-in for Lake's search: moments are sentences of the transcript, best first.
      const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
      if (terms.length === 0) return [];
      const has = (text: string) => terms.filter((t) => text.toLowerCase().includes(t)).length;
      const mark = (text: string) =>
        text
          .split(/\s+/)
          .map((w) => (terms.some((t) => w.toLowerCase().includes(t)) ? `[${w}]` : w))
          .join(" ");
      const hits: SearchHit[] = [];
      for (const s of store.values()) {
        if (since && Date.parse(s.memory.started_at ?? s.memory.created_at) < Date.parse(since)) continue;
        const inTitle = has(s.memory.title);
        const segs = s.transcript?.segments ?? [];
        const moments: Moment[] = segs
          .map((seg, i) => ({ seg, next: segs[i + 1], n: has(seg.text) }))
          .filter((x) => x.n > 0)
          .map(({ seg, next, n }) => ({
            start_ms: seg.start_ms,
            end_ms: next ? next.end_ms : seg.end_ms,
            snippet: `${mark(seg.text)}${next ? ` ${mark(next.text)}` : ""}`,
            speaker: seg.speaker,
            score: n / terms.length,
            all_words: has(`${seg.text} ${next?.text ?? ""} ${s.memory.title}`) === terms.length,
            in_title: inTitle > 0,
            by_meaning: false,
            near: [],
            fit: (has(`${seg.text} ${next?.text ?? ""} ${s.memory.title}`) === terms.length ? "words" : "some") as Moment["fit"],
          }))
          .sort((a, b) => b.score - a.score || a.start_ms - b.start_ms);
        if (moments.length === 0 && inTitle > 0) {
          moments.push({ start_ms: 0, end_ms: 0, snippet: mark(s.memory.title), speaker: null, score: inTitle / terms.length, all_words: inTitle === terms.length, in_title: true, by_meaning: false, near: [], fit: inTitle === terms.length ? "words" : "some" });
        }
        if (moments.length === 0) continue;
        const [best, ...rest] = moments;
        hits.push({ id: s.memory.id, rank: 0, ...best, more: rest.filter((m) => m.start_ms >= best.end_ms || m.end_ms <= best.start_ms).slice(0, 3) });
      }
      hits.sort((a, b) => Number(b.all_words) - Number(a.all_words) || b.score - a.score);
      return hits.map((h, i) => ({ ...h, rank: i }));
    },
    noteSearch: async (at, query) => {
      if (!config.search.remember) return false;
      if (lastNoted !== `${at} ${query}`) searchesKept += 1;
      lastNoted = `${at} ${query}`;
      return true;
    },
    trashCount: async () => trashed,
    emptyTrash: async () => {
      const n = trashed;
      trashed = 0;
      return n;
    },
    searchesKept: async () => searchesKept,
    clearSearches: async () => {
      const n = searchesKept;
      searchesKept = 0;
      return n;
    },
    setLabel: async (id, label, on) => {
      const s = get(id);
      const overrides = { ...s.memory.label_overrides };
      if (on === null) delete overrides[label];
      else overrides[label] = on;
      s.memory.label_overrides = overrides;
      s.memory.labels = settle(s.memory.routing, overrides, s.memory.hook_labels);
      updateSummary(s, { labels: s.memory.labels });
      touched(id);
      return structuredClone(s.memory);
    },
    warmRouter: async () => {},
    nameSpeaker: async (id, speaker, name) => {
      await delay(120);
      const s = get(id);
      const sp = s.speakers.find((x) => x.id === speaker);
      if (!sp) throw `No speaker ${speaker} in this memory`;
      const who = s.truth.get(speaker) ?? "";
      const n = name.trim();
      let voice: KnownVoice | null = null;
      if (n.toLowerCase() === "me") voice = mockVoices.find((v) => v.me) ?? null;
      else if (n) {
        voice = mockVoices.find((v) => !v.me && v.name.toLowerCase() === n.toLowerCase()) ?? null;
        if (!voice) {
          voice = { id: `v-${Date.now()}`, name: n, me: false, samples: 0 };
          mockVoices.push(voice);
        }
      }
      if (voice) voice.samples += 1;
      // this memory, then every memory where the same (seeded) person speaks unnamed
      for (const other of store.values()) {
        let touchedHere = false;
        for (const x of other.speakers) {
          const same = other === s ? x.id === speaker : other.truth.get(x.id) === who && x.source !== "user" && !x.voice_id;
          if (!same) continue;
          if (voice?.me) for (const y of other.speakers) if (y.me && y !== x) Object.assign(y, { me: false, voice_id: null, source: "" });
          Object.assign(x, voice
            ? { label: voice.me ? "Me" : voice.name, me: voice.me, voice_id: voice.id, source: other === s ? "user" : "voice", confidence: other === s ? null : 0.77 }
            : { me: false, voice_id: null, source: "", confidence: null });
          touchedHere = true;
        }
        if (!touchedHere) continue;
        let k = 0;
        for (const x of other.speakers) if (!x.voice_id) x.label = `Speaker ${++k}`;
        for (const seg of other.transcript?.segments ?? []) {
          const x = other.speakers.find((y) => y.id === seg.speaker_id);
          if (x) seg.speaker = x.label;
        }
        touched(other.memory.id);
      }
      return detailOf(s);
    },
    knownVoices: async () => structuredClone(mockVoices.filter((v) => v.samples > 0)),
    renameVoice: async (voice, name) => {
      const v = mockVoices.find((x) => x.id === voice);
      if (!v) throw `No remembered voice ${voice}`;
      v.name = name.trim();
      for (const other of store.values()) {
        let hit = false;
        for (const x of other.speakers) if (x.voice_id === voice) { x.label = v.name; hit = true; }
        for (const seg of other.transcript?.segments ?? []) {
          const x = other.speakers.find((y) => y.id === seg.speaker_id);
          if (x) seg.speaker = x.label;
        }
        if (hit) touched(other.memory.id);
      }
    },
    forgetVoice: async (voice) => {
      const i = mockVoices.findIndex((x) => x.id === voice);
      if (i >= 0) mockVoices.splice(i, 1);
      touched("");
    },
    setTitle: async (id, title) => {
      const s = get(id);
      s.memory.title = title;
      updateSummary(s, { title });
      touched(id);
      return structuredClone(s.memory);
    },
    setDone: async (id, todo, done) => {
      const s = get(id);
      const ticked = { ...s.memory.done };
      if (done) ticked[todo] = new Date().toISOString();
      else delete ticked[todo];
      s.memory.done = ticked;
      touched(id);
      return structuredClone(s.memory);
    },
    listRules: async () => ruleListing(),
    saveRule: async (rule) => {
      if (!rule.title.trim()) throw "a rule needs a name";
      if (rule.then.length === 0) throw "a rule needs something to do";
      const id = rule.id || `app.${rule.title.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
      const view = {
        ...builtIn(id, rule.title.trim(), rule.groups.map((g) => g.map((c) => `${c.field} ${c.op} ${JSON.stringify(c.values)}`).join(" and ")).join(" or "), rule.groups.flat(), rule.then),
        file: "app.toml", editable: true,
        simple: { ...rule, id },
      };
      const at = mockRules.findIndex((r) => r.id === id);
      if (at >= 0) mockRules[at] = view;
      else mockRules.push(view);
      return ruleListing();
    },
    tryRule: async (_id, rule) => {
      await sleep(200);
      const found = mockRules.find((r) => r.id === rule);
      if (!found) throw new Error(`there is no rule ${rule}`);
      return {
        holds: true,
        steps: (found.simple?.then ?? []).map((a) =>
          a.action === "anthropic.ask" || a.action === "openai.ask"
            ? { action: a.action, ok: true, note: a.action === "openai.ask" ? "asked ChatGPT" : "asked Claude", into: a.args.into ?? "claude", reused: new Date(Date.now() - 86400000).toISOString(), made: { kind: "document" as const, title: "Powder skis", body: "Pick the Maverick: it is $449.99 at Evo, the lowest price this week.\n\n- Maverick 105, $449.99, Evo\n- Sender 104, $499.00, REI" } }
            : a.action === "title.set"
              ? { action: a.action, ok: true, note: "titled it Powder skis" }
              : a.action === "memory.add"
                ? { action: a.action, ok: true, note: "added Powder skis to the memory" }
                : { action: a.action, ok: true, note: "would show it in Needs you" },
        ),
      };
    },
    deleteRule: async (rule) => {
      const at = mockRules.findIndex((r) => r.id === rule && r.editable);
      if (at < 0) throw `${rule} was not made in the app; remove it from its file`;
      mockRules.splice(at, 1);
      return ruleListing();
    },
    addLabel: async (name, color) => {
      const clean = name.trim().replace(/\s+/g, " ");
      const id = clean.toLowerCase().replace(/[^a-z0-9]+/g, "-");
      if (!id) throw "a label needs a name";
      if ([...LABELS, ...ownLabels].some((l) => l.id === id || l.name.toLowerCase() === clean.toLowerCase())) throw `there is a label ${clean} already`;
      const label = { id, name: clean, description: "A label of your own. Rules and you put it on memories.", color: color ?? (ownLabels.length % 6) + 1, own: true };
      ownLabels.push(label);
      return label;
    },
    removeLabel: async (id) => {
      const at = ownLabels.findIndex((l) => l.id === id && l.own);
      if (at < 0) throw `${id} is not a label of your own`;
      ownLabels.splice(at, 1);
    },
    setRuleOn: async (rule, on) => {
      if (on) rulesOff.delete(rule);
      else rulesOff.add(rule);
      return ruleListing();
    },
    ruleActivity: async (id, limit) =>
      ruleRuns()
        .filter((a) => id === null || a.memory_id === id)
        .slice(0, limit),
    stepValues: async (id) => structuredClone(waitingValues(id)),
    setStepValue: async (id, _rule, name, value) => {
      const values = waitingValues(id);
      const field = values.find((v) => v.name === name);
      if (!field) throw `this step sends no ${name}`;
      Object.assign(field, { value, by: "you", source: undefined });
      return structuredClone(values);
    },
    answerStep: async (id, rule) => {
      const s = get(id);
      s.memory.needs = (s.memory.needs ?? []).filter((n) => n.ask?.rule !== rule);
      touched(id);
      return structuredClone(s.memory);
    },
    undoRule: async (id, rule) => {
      const s = get(id);
      undone.add(`${id}/${rule}`);
      if (rule === "default.reminders") s.memory.needs = [];
      touched(id);
      return structuredClone(s.memory);
    },
    listPrompts: async () => structuredClone(prompts),
    savePrompt: async (name, text) => {
      if (!name.trim() || !text.trim()) throw new Error("a prompt needs a name and some text");
      const at = prompts.findIndex((p) => p.name === name.trim());
      if (at >= 0) prompts[at].text = text;
      else prompts.push({ name: name.trim(), text });
      return structuredClone(prompts);
    },
    removePrompt: async (name) => {
      prompts.splice(0, prompts.length, ...prompts.filter((p) => p.name !== name));
      return structuredClone(prompts);
    },
    listConnections: async () => structuredClone(connections),
    testConnection: async (id, key) => {
      await sleep(400);
      const c = connections.find((x) => x.id === id);
      if (!c) throw new Error(`Lake has no connection ${id}`);
      if (key === null && !c.has_key) throw new Error(`${id} has no key yet`);
      if (key !== null && !key.startsWith("sk-")) throw new Error(`${c.name} does not know this key. Copy it again from its key page.`);
      return "Checked by listing the models it can use. Nothing was billed and none of your text was sent.";
    },
    connectionChoices: async (id) => {
      if (id === "openai") return [{ value: "gpt-6.3-astra", label: "gpt-6.3-astra" }, { value: "gpt-6.1-terra", label: "gpt-6.1-terra" }, { value: "gpt-6-luna", label: "gpt-6-luna" }];
      return [
        { value: "claude-opus-5-6", label: "Claude Opus 5.6" },
        { value: "claude-sonnet-5-6", label: "Claude Sonnet 5.6" },
        { value: "claude-haiku-5-5", label: "Claude Haiku 5.5" },
      ];
    },
    connect: async (id, key, settings, caps) => {
      const c = connections.find((x) => x.id === id);
      if (!c) throw new Error(`Lake has no connection ${id}`);
      c.on = true;
      c.has_key = c.has_key || key !== null;
      c.settings = { model: id === "openai" ? "gpt-6.3-astra" : "claude-opus-5-6", ...c.settings, ...settings };
      c.used = c.used.map((u) => ({ ...u, cap: caps[u.name] ?? u.cap }));
      return "Checked by listing the models it can use.";
    },
    disconnect: async (id, forget) => {
      const c = connections.find((x) => x.id === id);
      if (!c) throw new Error(`Lake has no connection ${id}`);
      c.on = false;
      if (forget) {
        c.has_key = false;
        c.settings = {};
      }
    },
    openKeyPage: async () => {},
    listPlugins: async () => ({
      folder: `${libraryPath}/plugins`,
      scripts_folder: `${libraryPath}/scripts`,
      scripts: ["to-calendar.sh"],
      plugins: [
        { name: "needs-you", actions: [{ id: "needs-you.add", title: "Show in Needs you" }] },
        { name: "notes", actions: [{ id: "note.append", title: "Add a line to a note" }] },
        { name: "scripts", actions: [{ id: "script.run", title: "Run one of my scripts" }] },
      ].map((p) => ({ ...p, version: "1", os: ["macos", "windows", "linux"], dir: null, problem: null })),
    }),
    deleteMemory: async (id) => {
      get(id);
      store.delete(id);
      trashed += 1;
      touched(id);
    },
    modelsStatus: async () =>
      modelSpecs.map<ModelStatus>((spec) => ({
        spec,
        installed: installed.has(spec.id),
        path: `${libraryPath}/models/${spec.id}`,
      })),
    pullModel: async (id) => {
      const spec = modelSpecs.find((m) => m.id === id);
      if (!spec) throw `Unknown model ${id}`;
      void (async () => {
        const steps = 30;
        for (let i = 1; i <= steps; i++) {
          await sleep(100);
          const p: ModelProgressEvent = { id, done: Math.round((spec.size * i) / steps), total: spec.size };
          bus.emit("lake://model-progress", p);
        }
        // what follows the last byte: a short check, then a longer unpack
        for (const [step, ticks] of [["check", 3], ["unpack", 15]] as const) {
          for (let i = 0; i <= ticks; i++) {
            await sleep(100);
            const p: ModelProgressEvent = { id, step, done: Math.round((spec.size * i) / ticks), total: spec.size };
            bus.emit("lake://model-progress", p);
          }
        }
        installed.add(id);
        bus.emit("lake://model-progress", { id, done: spec.size, total: spec.size, finished: true } satisfies ModelProgressEvent);
        bus.emit("lake://models-changed", undefined);
        if (status.state === "attention" && installed.has(config.models.transcriber)) setStatus({ state: "ready" });
      })();
    },
    getConfig: async () => structuredClone(config),
    setConfig: async (next) => {
      config = structuredClone(next);
      return structuredClone(config);
    },
    exportAll: async () => {
      if (!config.export.enabled || config.export.path.trim() === "") throw "Export is not configured";
      await sleep(400);
      return [...store.values()].filter((s) => s.summary.status === "done").length;
    },
    reindex: async () => {
      await sleep(300);
      return store.size;
    },
    deviceState: () => droplet.state(),
    setGestures: (off, rules) => droplet.set(off, rules),
    setPreroll: (seconds) => droplet.setPreroll(seconds),
    deviceSync: (deleteAfter) => droplet.sync(deleteAfter),
    deviceRelease: async () => undefined,
    devicePresent: async () => params.get("droplet") !== "none",
    reveal: async (path) => {
      console.info(`[mock] reveal ${path}`);
    },
    updateInfo: async () => update,
    updateCheck: () => check(true),
    updateDownload: () => check(false),
    updateSetPrefs: async ({ auto, channel }) => {
      const switched = channel !== undefined && channel !== update.channel;
      setUpdate({
        auto: auto ?? update.auto,
        channel: channel ?? update.channel,
        ...(switched ? { phase: { state: "idle" } as UpdatePhase, last_checked: null } : {}),
      });
      if ((auto || switched) && update.auto) void check(false);
      return update;
    },
    updateRestart: async () => {
      if (status.state === "working") throw "Lake will update when the import finishes.";
      if (update.phase.state !== "ready") throw "There is no update ready to install.";
      setPhase({ state: "installing", version: update.phase.version });
      await sleep(1200);
      window.location.reload();
    },

    loginItem: async () => loginItem,
    setLoginItem: async (enabled) => {
      await sleep(120);
      if (loginMode === "fail") throw "Lake could not add itself to the programs that open at login.";
      loginItem = { ...loginItem, enabled };
      return loginItem;
    },

    onStatus: async (cb) => bus.on<Status>("lake://status", cb),
    onProgress: async (cb) => bus.on<ProgressEvent>("lake://progress", cb),
    onRecording: async (cb) => bus.on<RecordingStatus>("lake://recording", cb),
    onProtecting: async (cb) => bus.on<[number, number]>("lake://protecting", ([done, of]) => cb(done, of)),
    onUnprotecting: async (cb) => bus.on<[number, number]>("lake://unprotecting", ([done, of]) => cb(done, of)),
    onMemoryUpdated: async (cb) => bus.on<string>("lake://memory-updated", cb),
    onImportDuplicate: async (cb) => bus.on<{ id: string; name: string }>("lake://import-duplicate", cb),
    onDeviceSync: async (cb) => bus.on<SyncEvent>("lake://device-sync", cb),
    onDevicePresent: async (cb) => bus.on<boolean>("lake://device-present", cb),
    onModelProgress: async (cb) => bus.on<ModelProgressEvent>("lake://model-progress", cb),
    onModelsChanged: async (cb) => bus.on<undefined>("lake://models-changed", () => cb()),
    onDragDrop: async (cb) => dragHandlers(cb),
    onUpdate: async (cb) => bus.on<UpdateInfo>("lake://update", cb),

    audioUrl: (path) => audioUrls.get(path) ?? path,
    pickAudioFiles: async () => {
      await sleep(150);
      return ["/Users/you/Downloads/voice-memo-0413.m4a"];
    },
    pickFolder: async () => {
      await sleep(150);
      return "/Users/you/Documents/Notes";
    },
  };
}
