# Lake: Phase 0 research and scaffold

**State: Phase 0 draft, November 4, 2026.** Lake is the desktop application for Droplet. This
document records what we found and what we propose Lake should be: product, architecture,
languages, frameworks, device interface, models, learning, GUI, tooling, and the Phase 1 plan.
Every choice below is marked **Proposed** until the user confirms it; §9 lists the decisions
that need the user. Sources for the landscape claims are in Appendix A (research briefs,
November 2026); device facts come from this repository (`docs/FIRMWARE.md`, `docs/STORAGE.md`,
`firmware/droplet/include/offload_proto.h`, `firmware/host/droplet_sync.py`).

## 0. Recommendations at a glance

| Question | Proposed | Why (short) | Confidence |
|---|---|---|---|
| Repository | Lake gets its own public repository (`droplet-audio/lake`), itself a monorepo (Cargo workspace + one web UI package). The device protocol is pinned to a droplet-device commit and tested against the firmware's `offload_sim` | Open source from day one needs a public repo; this repository carries supplier and ordering material and a 3-minute KiCad/NCS toolchain install that an app contributor should never see | High |
| Languages | Rust for everything that runs on the user's machine (device I/O, audio, ML orchestration, storage, CLI, app backend); TypeScript for the GUI; Python only in the benchmark harness | Every on-device ML engine worth using is a C/C++ library with maintained Rust bindings; one static binary per OS; memory-safe parsing of untrusted USB bytes; the UI stays a thin, replaceable layer | High |
| Desktop framework | Tauri 2 (Rust backend, system webview, React + TypeScript UI, design tokens as CSS variables) | 10–20 MB installers, native tray/menus/notifications/updater, signing and notarization in the bundler, the core is a plain Rust library so the GUI can be swapped (Electron, or a native shell) without touching logic | Medium-high (Linux webview risk, §5.2) |
| Device interface | The existing vendor bulk protocol (`DRQ1`/`DRS1`) over `nusb`, hotplug-driven, ported from `droplet_sync.py` with the same guarantees (CRC per chunk, resume, time sync, clock correction, never delete without a verified copy) | It exists, it is simulated and tested, and it gives Lake status, settings and time sync that mass storage would not | High |
| Transcription | An `Engine` trait with two shipped backends: sherpa-onnx (NVIDIA Parakeet TDT 0.6B v3, CPU int8, 25 languages) as the default, whisper.cpp (large-v3-turbo, GPU where present) as the second; the benchmark in §6 picks per language and hardware | Best accuracy per CPU-second today on English and 25 European languages (about ten times faster than Whisper turbo on a laptop CPU, lower English error, word times); Whisper covers 99 languages and is the robustness reference | Medium-high (the bench decides per language, §5.6) |
| Speakers | Silero VAD; diarization by `speakrs`, a Rust port of pyannote community-1, with the sherpa-onnx pipeline as the fallback; wearer detection from the two-mic geometry plus an opt-in voice enrolment; speaker identities stay local | The wearer is the one speaker we can detect physically (end-fire, +1.7 samples, +1.3 dB on MIC1), which is the single most useful label for a memory assistant | Medium (geometry cue verified only on hardware, Phase 2) |
| Categorization and learning | Three tiers: structural features, a multilingual embedding model with a prototype classifier that learns from every correction instantly, and an optional local LLM (llama.cpp, 4B class) for titles, summaries, action items and constrained category suggestions with the user's corrections as few-shot examples | Learning from corrections without training runs; the LLM is optional so an 8 GB laptop still gets a working app | Medium-high |
| Library | A plain folder (`~/Lake`): one directory per memory with the device bytes, playable audio, transcript JSON, memory JSON and Markdown; SQLite (FTS5 + vectors) is a rebuildable index | Survives the app, syncable, greppable, hackable; `lake reindex` rebuilds everything from files | High |
| Vaults | Markdown with YAML properties is the universal interface: Obsidian is served natively (folder in the vault, templates, URI); Notion and Google Docs by opt-in exporters that say in plain words that text leaves the machine | Obsidian is files; the others are cloud services and must never be silent | High |
| Extensibility | `hooks/` scripts directory (git-hooks style, JSON on stdin), a full CLI (`lake`) over the same core, `lake.toml`, export templates; later WASM plugins (Extism) and an opt-in local MCP server | Customisation that works from day one with any language, with sandboxed in-process plugins as the deeper path | High |
| Distribution | Signed and notarized `.dmg`, signed `.msi`, AppImage + `.deb`/`.rpm` (Flatpak later), updater with signed manifests, models downloaded on first run with pinned hashes | What "it must work, always" means on day one of a tester's machine | High; needs Apple and Windows signing accounts (§9) |
| Licence | Apache-2.0 for Lake; only permissively licensed models by default | Maximum reuse; GPL is the alternative if the user wants copyleft (§5.13) | User decision |

## 1. What Lake is

Lake turns the clips a Droplet records into **memories**: transcribed, speaker-labelled,
categorised, searchable, and written into the user's own notes. The core loop is one sentence:
*plug the Droplet in, and a minute later every new clip is a memory you can read, search and
hand to your vault.* Nothing leaves the computer.

Vocabulary used from here on: **Droplet** the device; **clip** the device's recording; **memory**
a clip (or an imported file) after Lake has processed it; **library** the folder where
memories live; **vault** the user's own notes (Obsidian folder, Notion, Google Docs, ...);
**engine** a local model runtime (ASR, diarization, embedding, LLM).

### 1.1 Principles, as design rules

| User principle | What it means in Lake |
|---|---|
| Designed as Apple would: seamless, few indicators, always works | One window, one status line with five states (§3.2), zero configuration before the first memory appears, every error carries its next action, every pipeline step is resumable and idempotent so a crash or a pulled cable never costs data or attention |
| Open source and customisable | Public repository from the first commit, a CLI that can do everything the GUI does, a hooks directory that runs the user's scripts on every event, documented file formats, export templates, plugin sandbox later |
| Privacy and security first, no cloud | No network access by default; the only egress is model downloads the user asks for, an opt-in update check, and integrations the user turns on one by one, each labelled with what leaves the machine. Device and file inputs are treated as untrusted and parsed in Rust |
| Plays well with Obsidian, Docs, Notion | Markdown with properties is the native export; Obsidian gets first-class treatment; cloud vaults get explicit exporters |
| Most accurate on-device transcription and classification; it just works | Engine abstraction, a benchmark that runs the real device codec, a default model that runs on CPU, GPU used when present, learning from corrections without training runs |

### 1.2 Non-goals for v0

No phone app, no Bluetooth (the radio is unused in the alpha), no live streaming from the device
(the vendor protocol is request/response; the PCM debug stream stays a bench tool), no cloud
models and no "hybrid" mode, no accounts, no telemetry, no multi-user library. The core is written
so that a phone companion or a BLE path can reuse it later (`lake-core` has no desktop
dependency), but nothing in Phase 1 or 2 depends on that.

## 2. What the device gives Lake (the contract)

Everything in this section is implemented in `firmware/` and simulated by
`firmware/droplet/tests/offload_sim.c`; none of it has run on hardware yet (STATUS.md). Lake is
built against the simulator first and the board second.

### 2.1 USB identity and interfaces

| Item | Value | Lake consequence |
|---|---|---|
| Device | USB 2.0 full speed (12 Mbit/s) composite, VID 0x1915 / PID 0x5244 (**placeholders**, `CONFIG_DROPLET_USB_VID/PID`), MCUboot recovery PID 0x5245; strings "Droplet" / "Droplet recorder"; **serial number from the nRF5340 hardware ID** (`CONFIG_HWINFO`) | Lake matches VID/PID and keys libraries, clock offsets and settings per serial number; the placeholder PID must be replaced before testers (§9) |
| Interface 0, 1 | CDC-ACM: shell (`droplet status`, `droplet clips list`, ...) | Not used by Lake in Phase 1 (diagnostics only) |
| Interface 2, 3 | CDC-ACM: mcumgr SMP, MCUboot serial recovery | Firmware update from Lake in Phase 2 (port of `droplet_smp.py`) |
| Interface 4 | Vendor bulk, class 0xFF / subclass 0x44 / protocol 1, one bulk OUT + one bulk IN, 64-byte packets | Lake's data path. Windows binds WinUSB from the MS OS 2.0 descriptors (no driver, no Zadig); macOS needs nothing; Linux needs the udev rule `firmware/host/70-droplet.rules` (also silences ModemManager on the two serial ports) |

### 2.2 Offload protocol (`DRQ1` / `DRS1`, protocol 1)

Request 24 bytes, response 16-byte header + payload + 12-byte trailer (CRC-32 of the payload,
final status, valid length). Little-endian. A response whose length is a multiple of 64 ends in a
zero-length packet.

| cmd | Lake uses it for |
|---|---|
| 1 HELLO | firmware version, free bytes, clip count, max chunk (65536), device time, time-valid flag, store kind, max clips (1024) |
| 2 LIST | one 20-byte entry per clip: id, start_unix, duration_ms, bytes, flags (truncated / damaged / open / time approximate) |
| 3 READ | 64 kB chunks of the record stream of (id, start_unix) from an offset; CRC per chunk; `final_status`/`valid_len` mark a failure mid-stream |
| 4 DELETE | only after a verified copy and only under the user's policy (§3.4) |
| 5 SET_TIME | at every connection, before anything else |
| 6 GET_STATUS | 68 bytes (v4): recorder state, preroll, USB power, charging, Vbat, temperature, encoder load, uptime, flags (time approximate, store low/full, charged, temperature-blocked, low battery), flags2 (audio stall, cell fault, crash-loop halt, PSRAM ring), **boot_id + boot_ms** (clock correction), preroll length and maximum (30 s SRAM, 820 s PSRAM) |
| 7 SET_PREROLL, 8 SET_LED | the two user settings the device has |
| 9 PCM | raw 16 kHz stereo (debug builds only): a bench tool, not a product feature |

Clips are addressed by **(id, start_unix)**; ids can repeat after a delete and a reboot.

### 2.3 Clip format

```
record stream = stamp record, then one frame-pair record per 20 ms:
  [u16 len_L][u16 len_R][len_L bytes Opus L][len_R bytes Opus R]       (L = MIC1 at the point, R = MIC2 at the bottom)
stamp record  = u16 0 | u16 len | "DCM1" | u32 boot_id | u64 boot_ms | u32 last_unix | u32 flags | u32 prev_id [| u32 press_ms]
                (len 28 before Dec 2026, 32 with press_ms; read any len >= 28 and skip 4 + len)
```

Opus CELT (`RESTRICTED_LOWDELAY`), 16 kHz mono per mic, 20 ms frames, 40 kbit/s CBR: exactly
100 bytes per packet, 204 bytes per record, 10.2 kB/s, **36.7 MB per hour**. The NAND holds about
14 h (502 MiB). A clip is closed at 4 h and continues in a new clip (**rollover**, `prev_id`,
no gap). A clip that was being written at a power cut comes back `truncated` (the last 20 ms
page lost); one with missing blocks comes back `damaged` (reads return `-EBADMSG` for the hole).
The host reference container is **DRP1**: `"DRP1"` + 32-byte header + the record stream.

What the Python reference does with it, and Lake must reproduce (`droplet_sync.py`, 1 400 lines,
tested against the simulator): Ogg Opus per mic with pre-skip 3840 (80 ms, so a decoder
converges before the first audible sample), `OpusHead` output gain +18 dB (the wearer sits near
−48 dBFS raw; r2 audio review suggests 12 dB plus a limiter for s16 paths), a rollover
continuation primed with the previous clip's last five packets so two files join without a pop,
tags with clip id, start, flags, boot stamp and channel.

### 2.4 Time

The device clock survives the user's power-off and warm resets and is lost only by a cold boot;
every clip carries (boot_id, boot_ms). At every connection the host sets the clock and records
`offset = host_ms − device boot_ms` for the current boot_id; every clip of that boot is corrected
(`start = boot_ms + offset`) and clips pulled earlier under an approximate time are renamed.
Clips of an earlier cold boot that never met a host stay approximate (a `~` prefix in the
reference tool). Residual error within one boot: crystal drift, ≤ 2 s per 12 h.

Lake keeps the same `boots` table per device serial and shows "time estimated" on such memories
instead of a `~` in a file name.

### 2.5 Throughput and the plug-in moment

| Stage | Number |
|---|---|
| Device-limited transfer | 0.5–0.8 MB/s (NAND on 1-bit SPI at 8 MHz, full-speed USB); 46–73 s per hour of audio; QSPI reads are the firmware upgrade path |
| Device listing | LIST of 1024 clips is 20 kB: instant |
| Boot NAND scan | the device is ready 0.5–3.8 s after wake; plugging USB wakes a soft-off unit |

So "instantly reads from Droplet when plugged in" means: the connected state and the list of new
clips appear within a second; audio arrives at the device's pace with a progress indicator;
transcription of a clip starts as soon as that clip is complete, while later clips are still
copying.

### 2.6 Audio characteristics that shape the ML choices

From `docs/review/audio.md` and `r2-audio.md` (estimates until the bench tests run):

| Property | Value | Consequence for Lake |
|---|---|---|
| Wearer level | ≈ −48 dBFS RMS raw, mouth ≈ 22 cm above MIC1; a partner at 1 m ≈ −60 dBFS, at 2 m ≈ −66 dBFS | Normalise level before ASR; consider per-speaker gain, not one global gain |
| Wearer geometry | end-fire on the mic pair: MIC1 leads by ≈ 105 µs (1.7 samples at 16 kHz), ≈ +1.3 dB louder on MIC1; a talker in front arrives broadside (≈ 0 delay, ≈ 0 dB) | A cheap wearer-vs-others cue from TDOA (GCC-PHAT) and ILD per segment; verify on hardware |
| Chest colouration | lavalier "chest dip" 3–6 dB at 2–5 kHz, boom near 700 Hz | +4 dB shelf above 3 kHz on wearer segments (the reference tool's `--eq-wearer`) |
| SNR | quiet room: wearer ≈ 39 dB, partner at 1 m ≈ 27 dB; café: the partner's SNR goes negative | Noise-robust ASR matters more than clean-speech WER; far-talker accuracy is the hard case |
| Codec | 16 kHz, CELT 40 kbit/s CBR per mic, 80 Hz high-pass on the device | Whisper and Parakeet take 16 kHz directly (no resampling); coding noise is uncorrelated between channels, so beamforming on coded audio gains little (audio review); keep the two channels for cues and sum or select, do not beamform |
| Clip head | every clip starts mid-stream; 80 ms of decoder convergence; preroll clips start up to 30 s (820 s with PSRAM) before the button press | Trim the first 80 ms; treat the preroll as part of the memory |

### 2.7 What Lake must never do

Delete on the device without a verified copy (size equals the LIST entry, CRC-32 of the data and
of every written file re-checked) and without the user's policy allowing it; write a final memory
from a partial transfer; change the device clock backwards; treat `truncated` or `damaged` as
failures (they are memories with a note); trust a length field from the device or a file without
bounds checks.

### 2.8 Firmware asks that come out of Lake's design

Not blockers for Phase 1 (the simulator has none of them); listed so they reach the firmware
backlog:

1. A real USB PID (Nordic's PID programme or pid.codes) before testers, plus a stable serial
   number (present: `CONFIG_HWINFO`).
2. HELLO or GET_STATUS should report the **device serial / hardware id** in-band as well, so a
   simulator or a pipe transport can be keyed like USB.
3. D27 (mass storage) is **not needed** for Lake; keeping the vendor protocol as the only data
   path saves firmware effort.
4. A "clip was pulled" mark, or a host-settable per-clip flag, would let the device show
   "copied" state without Lake deleting anything (optional; Lake can live without it).
5. QSPI NAND reads (STORAGE.md "Not done") would cut sync time about 3×.

## 3. The experience

### 3.1 Three moments

1. **Plug in.** The Droplet is plugged into any USB-C port. Within a second the window (or the
   menu-bar/tray icon, if the window is closed) says *Droplet connected · copying 3 of 7*. Audio
   copies at the device's pace; each finished clip is already being transcribed while the next
   copies. When the last one is done the status reads *Up to date* and a system notification
   says *3 new memories* if the window is not in front. The user did not click anything.
2. **Read and search.** Memories are a list grouped by day: time, duration, a title Lake wrote,
   a category chip, the people in it, one line of summary. Opening one shows a player with a
   waveform coloured by speaker, the transcript with speaker labels and clickable times, the
   summary and action items, and the tags. Editing a title, a category, a speaker name or a
   transcript word is in place; every edit is a correction Lake learns from. Search (⌘K / Ctrl+K)
   is full-text and semantic in one box.
3. **Hand off.** If a vault is configured, every memory is written there as it is finished (or
   on demand with one button). Obsidian users see a note with properties and the audio embedded;
   others get Markdown, DOCX or an opt-in Notion/Google Docs export.

### 3.2 One status, five states

The product has a single status indicator, shown in the window toolbar and mirrored in the
tray/menu-bar icon. Nothing else blinks.

| State | Text | Detail available on click |
|---|---|---|
| Idle | *Ready* (no Droplet) | last sync time, library size |
| Connected / copying | *Droplet connected · copying 3 of 7* with a progress bar | battery, space left, per-clip progress |
| Processing | *Transcribing · 2 left · about 4 min* | per-memory stage (transcribing, labelling speakers, summarising) |
| Done | *Up to date* | nothing to do |
| Attention | *Needs attention* with **one** sentence and **one** action (*Reconnect the cable*, *Free up 2 GB*, *Download the speech model*) | the log |

Rules: no spinners without a count or a time; no modal dialogs during a sync; errors are
sentences with a verb; the app never asks a question it can answer with a safe default.

### 3.3 Window sketch (Phase 1, to be restyled in Phase 2)

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   Lake            [ Droplet connected · copying 3 of 7 ▓▓▓▓▓░░░ ]   ⌘K │
├───────────────┬──────────────────────────┬───────────────────────────────────┤
│ Timeline      │ Today                    │ Standup with Anna and Tom          │
│ Starred       │ ▸ 09:12  14 min  Standup │ Tue 4 Nov · 09:12 · 14 min · You, │
│               │   with Anna and Tom      │ Anna, Tom           [Meeting ▾]    │
│ Categories    │   Meeting · You, Anna..  │ ──────────────────────────────────│
│  Meetings  12 │ ▸ 11:40   2 min  Idea:   │ ▁▂▃▅▆▅▃▂▁▂▃▅▇▅▃▂▁  ▶ 03:12 / 14:02│
│  Ideas      4 │   enclosure gasket       │                                    │
│  Notes      9 │   Idea · You             │ You   09:12  So the plan for the   │
│  Calls      3 │                          │              rev A3 boards is...   │
│ People        │ Yesterday                │ Anna  09:12  Did the mics arrive?  │
│  Anna         │ ▸ 16:05  41 min  Walk    │ You   09:13  Not yet, the global   │
│  Tom          │   with Tom about hiring  │              sourcing order...     │
│ Device        │   Conversation · You, Tom│ ──────────────────────────────────│
│  87 % · 11 h  │                          │ Summary · Actions (2) · Tags       │
└───────────────┴──────────────────────────┴───────────────────────────────────┘
```

Platform adaptation without forking the UI: native title bar and traffic lights on macOS,
standard title bar on Windows and Linux; system font stack; the OS accent colour; light and
dark from the OS; reduced-motion respected; all colours, radii and spacing are design tokens
(CSS variables) scoped by a `data-platform` attribute, so Phase 2 can give each OS its own skin
without touching components. All user-facing strings live in one locale file from the first
commit.

### 3.4 Device policy

The Droplet keeps its clips until the user says otherwise. Default: *Keep clips on the Droplet
until it is nearly full, then free the oldest copied ones* (the device reports store low/full).
Alternatives in Settings: *Free up the Droplet after every copy* and *Never delete*. The rule
behind all three: a clip is deleted on the device only after Lake has re-verified its copy on
disk (§2.7).

### 3.5 Import without the device

Dropping any audio or video file on the window (or `lake import FILE`) runs the same pipeline
with source "file". A developer toggle, *Emulate Droplet audio*, passes an imported file through
the firmware's own Opus encoder (the `pair_encoder` host build) so the benchmarks and the demo
sound like the device before the device exists. This is how Phase 1 is tested and benchmarked.

### 3.6 Onboarding

Three screens, no account: choose where memories live (default `~/Lake`), download the speech
model (size shown; one click; can wait), *Start Lake when I log in so clips copy themselves*
(on by default on macOS and Windows, off on Linux until the udev rule is installed, which the
same screen offers to do). Then the empty library says: *Plug in your Droplet, or drop an
audio file here.*

### 3.7 Acceptance targets for Phase 1

| Measure | Target |
|---|---|
| Plug-in to "Droplet connected" | < 1 s with the app running; < 3 s from the tray agent |
| Sync throughput | device-limited (≥ 0.5 MB/s against the simulator over USB-speed pipes); survives a cable pull every 9 kB with no data loss (the firmware's own soak test, ported) |
| Transcription speed, default model, CPU only | 1 h of audio in < 5 min on an Apple M1 with 8 GB; < 10 min on a 4-core x86 laptop without GPU |
| Memory | < 300 MB idle; < 2.5 GB during transcription with the default model; LLM tier only when ≥ 16 GB or the user opts in |
| Cold start to a usable window | < 1.5 s |
| Idle | 0 % CPU, no network connections |
| Data safety | `lake reindex` rebuilds an identical index from the library files; killing the app at any point loses at most the stage in flight, never audio |
| Accessibility | every control reachable by keyboard; VoiceOver/NVDA labels on list, player and transcript |

## 4. Architecture

### 4.1 Layers

```
┌────────────────────────────────────────────────────────────────────────────┐
│ GUI (Tauri 2 app: React + TypeScript in the system webview)                 │  thin: views, tokens, i18n
├────────────────────────────────────────────────────────────────────────────┤
│ lake-cli (`lake sync|import|transcribe|export|search|reindex|bench|mcp`)    │  same core, scriptable
├────────────────────────────────────────────────────────────────────────────┤
│ lake-core: domain model · pipeline + job queue · library (files) ·          │  Rust library, no GUI
│            index (SQLite FTS5 + vectors) · config · hooks · exporters        │  dependency
├──────────────┬───────────────┬────────────────────┬────────────────────────┤
│ lake-device  │ lake-audio    │ lake-ml             │ lake-export            │
│ DRQ1 client, │ Opus/Ogg,     │ Engine traits +     │ Markdown/Obsidian,     │
│ nusb hotplug,│ DRP1, peaks,  │ backends: sherpa-   │ DOCX, JSON, Notion and │
│ simulator,   │ loudness, EQ, │ onnx, whisper.cpp,  │ Google Docs (opt-in)   │
│ SMP (P2)     │ playback      │ llama.cpp, ONNX RT  │                        │
└──────────────┴───────────────┴────────────────────┴────────────────────────┘
```

The GUI talks to `lake-core` through Tauri commands and events only; the CLI links it directly.
A second front end (a native macOS shell, or Electron if the Linux webview disappoints) would
need a small JSON-RPC adapter and nothing else.

### 4.2 The pipeline as a state machine

Each memory moves through stages recorded in SQLite; each stage is idempotent and writes its
output to the memory's directory before marking itself done, so any crash resumes at the stage
boundary. Stages run in a bounded job queue (one ML job at a time by default, N copy jobs).

| Stage | Input → output | Notes |
|---|---|---|
| `copy` | device chunks → `source.drp` | resume from the partial file; CRC per chunk; chunk size halves after a link loss (ported from `pull_clip`) |
| `decode` | `source.drp` or an imported file → 16 kHz PCM (both channels), `audio.ogg`, `peaks.bin`, loudness | the playable file is a lossless repackaging of the device packets (§5.5) |
| `segment` | PCM → speech regions (VAD), wearer cue per region (TDOA/ILD) | 2-mic cue only for device clips |
| `transcribe` | regions → words with times and confidence, per language | engine and model recorded in `transcript.json` |
| `speakers` | PCM + words → speaker segments, "You" assignment, local speaker ids | embeddings stored only locally, opt-in persistence |
| `enrich` | transcript → category, tags, title, summary, actions, entities | tier 0 + 1 always; tier 2 (LLM) if enabled and the hardware allows |
| `write` | all of the above → `memory.json`, `memory.md`; index update | the point at which the memory appears in the list (it appears earlier as "copying"/"transcribing" with a placeholder title) |
| `export` | `memory.md` + templates → vault | retried independently; failures never block earlier stages |
| `hooks` | each stage end fires `on-<stage>` scripts | §5.11 |

Re-running a stage (new model, user asked for a re-transcription) invalidates downstream stages
only; corrections survive re-runs (they are stored separately and re-applied).

### 4.3 Data model (the nouns)

| Entity | Fields (abridged) |
|---|---|
| Device | serial, name, firmware, last seen, settings cache, boots {boot_id → offset_ms} |
| Memory | id (ULID), source (droplet/file), device serial, clip id + start_unix, start time + whether estimated, duration, flags (truncated, damaged, rollover prev/next), title, category, tags, people, summary, actions, language(s), engine versions, stage states |
| Segment | memory id, start/end ms, speaker id, text, words [{t0, t1, text, confidence}], channel cues |
| Speaker | local id, display name (or "Speaker 2"), embedding(s), is_wearer, enrolment source |
| Category | name, description, colour, prototype vector(s), examples count |
| Correction | memory id, field, old → new, timestamp (feeds learning and few-shot prompts) |
| Job | memory id, stage, state, attempts, last error |

### 4.4 Library layout (files are the truth, SQLite is the index)

```
~/Lake/
  lake.toml                      config (models, language, categories, exports, device policy)
  lake.sqlite                    index: memories, segments, FTS5, vectors, jobs, corrections, boots
  memories/2026/11/04/
    20261104T091203-01JC4Q7F3A/  local time + ULID
      source.drp                 the device bytes, unchanged (or the imported original)
      audio.ogg                  playable Ogg Opus, both mics, no re-encode
      peaks.bin                  waveform peaks for the UI
      transcript.json            words, times, speakers, confidences, engine/model versions
      memory.json                title, category, tags, people, summary, actions, provenance
      memory.md                  the human-readable note (also what the vault export starts from)
  learned/                       prototypes, speaker enrolments, vocabulary (JSON; portable)
  models/                        downloaded model files and the manifest they were verified against
  hooks/on-copy/ on-transcript/ on-memory/ on-export/   user scripts
```

`lake reindex` rebuilds `lake.sqlite` from `memories/**` and `learned/` and must produce an
identical index (a Phase 1 test). The library can live in a synced folder; the SQLite file is
disposable, so sync conflicts cannot lose a memory.

### 4.5 Cross-cutting

- **Concurrency**: one Tokio runtime in the core; ML engines run on a dedicated thread pool with
  a priority order copy > transcribe > speakers > enrich, so the device drains first.
- **Observability**: a rotating local log file, a *Log* view in Settings, `lake doctor` (device,
  models, GPU, disk, hooks), and a per-memory provenance block (which model, which version, how
  long). No telemetry.
- **Versioning**: `transcript.json` and `memory.json` carry a schema version; the library has a
  `format` field in `lake.toml`; migrations are forward-only and tested on fixture libraries.

## 5. Technology decisions

Each subsection states the alternatives, the verdict and why. Versions and dates are from the
November 2026 research briefs in Appendix A unless marked otherwise.

### 5.1 Languages

| Option | Finding | Verdict |
|---|---|---|
| **Rust core + TypeScript UI** | whisper.cpp (`whisper-rs` 0.16), sherpa-onnx (official `sherpa-onnx` crate 2.0.1, Oct 2026; the older `sherpa-rs` wrapper is deprecated), llama.cpp (`llama-cpp-2` 0.1.161, updated Nov 3, 2026), ONNX Runtime (`ort` 2.0 rc), embeddings (`fastembed` 7.5), USB (`nusb` 0.2.9, pure Rust), Opus (`opus` 0.4 over bundled libopus), SQLite (`rusqlite` 0.41 with FTS5, `sqlite-vec` 0.1.9) are all maintained Rust crates; one binary per OS; untrusted bytes parsed in a memory-safe language; the same core already ships in Hyprnote, Meetily, Vibe and Screenpipe | **Proposed** |
| Python core (PyInstaller / briefcase) | Richest ML ecosystem (pyannote, NeMo, transformers) but 300 MB+ bundles, slow start, fragile per-OS packaging, the GIL in a pipeline that must copy, decode and transcribe at once | Rejected for the app; **kept for `bench/`** (WER/DER tooling, dataset prep, model conversion) |
| Swift / Kotlin / C# native | Three UIs and three cores, or one core in a language with weaker ML bindings | Rejected (shared-logic requirement); a native macOS shell over `lake-core` stays possible in Phase 2 |
| Go (Wails) | Fine language, thinner ML and USB bindings than Rust, cgo friction with ggml | Rejected |

### 5.2 Desktop framework

| Option | State (Nov 2026) | Finding | Verdict |
|---|---|---|---|
| **Tauri 2** | 2.12.5 (Oct 21, 2026); plugins updater 2.14, single-instance 2.5, autostart 2.7, notification 2.8, deep-link 2.6, shell/sidecar 2.6; tray in core | Rust backend is the core itself (no bridge); installers ≈ 8–20 MB; native menus, tray, notifications, signing and notarization in the bundler; shipping in GitButler, Yaak, Hyprnote, Meetily, Vibe. **Cost:** the UI runs in the system webview (WebView2, WKWebView, WebKitGTK), so CSS and media behaviour differ per OS, and **WebKitGTK is the only Linux backend**: the Servo/Verso alternative is archived (Oct 2025) and its Tauri path is "in limbo" (maintainer, Jun 2026) | **Proposed**, with the Linux mitigation below |
| Tauri 3 (alpha 5, Oct 2026) with the CEF runtime | Bundled Chromium on all three desktops, "hundreds of MB larger", 1 GB CEF download at first build, Windows unsandboxed, no stable date; "keep production apps on 2.x" | The escape hatch for Linux (or everywhere) if WebKitGTK fails us: same Rust code, same UI, a runtime switch | Watch; adopt when stable if needed |
| Electron | 45.2 (Nov 2026), Chromium 156, identical rendering everywhere, best screen-reader support, WebUSB/Web Serial built in | 100 MB+ installers and a Node process beside the Rust core (N-API or sidecar); fully viable | Fallback; the UI is plain web so the port is the adapter, not the app |
| Flutter desktop | 3.47 (Aug 2026), pixel-identical rendering, `flutter_rust_bridge` 2.13 | A second UI language (Dart) and a theme system that fights "looks native on each OS"; weaker for web-design tooling | Rejected |
| Dioxus 0.7 / Blitz | Webview by default (same Linux problem), native renderer "beta, not production quality", accessibility "a goal" | Premature | Rejected for now |
| Slint, Iced, egui, GPUI | Slint 1.18 (Sep 2026), Iced 0.14 (Dec 2025), egui 0.37 (Oct 2026), gpui-component 0.9 (Nov 2026) | Own renderers, consistent; accessibility partial (Slint text inputs only since 1.18; Iced none in mainline; GPUI an unstable git-pinned chain); visual fidelity below the target except Slint | Rejected for an Apple-grade UI in Phase 1 |
| Avalonia, Qt, Compose Multiplatform | Avalonia 12 (Apr 2026), Qt 6.12 LTS (Sep 2026), Compose Multiplatform 1.11 (May 2026) | Mature, consistent, but C#/C++/Kotlin cores or FFI to Rust, 40–100 MB, Qt licensing | Rejected |

Linux mitigation: the UI is kept to plain DOM and CSS (no WebGL, no heavy canvas, waveform as a
pre-rendered peaks image), audio playback is native (§5.5), and milestone L0 includes a WebKitGTK
smoke test on Ubuntu 24.04 and Fedora; if scrolling or rendering is not acceptable, the Linux
build moves to the CEF runtime or to Electron without touching `lake-core`.

UI stack inside the webview: React 19 + TypeScript + Vite; Radix primitives for accessible
menus/dialogs; CSS variables as design tokens; no component framework with its own look. Svelte 5
is the lighter alternative if the user prefers it (§9).

### 5.3 Repository and monorepo

| Option | Finding | Verdict |
|---|---|---|
| **Separate public repository `droplet-audio/lake`, monorepo inside** (Cargo workspace + one web package) | Open source from day one without publishing supplier, ordering and battery material; CI without KiCad/NCS; its own issues, releases, contributors. Inside, one workspace keeps core, CLI and app in lockstep | **Proposed** |
| `lake/` inside droplet-device | Atomic protocol changes and one CI; but Lake is only open source if this whole repository is, and every Lake contributor clones hardware, datasheets and firmware | Only if the user intends to publish droplet-device as is |
| Polyrepo (core, cli, app) | Version skew between core and app for no benefit at this size | Rejected |

Protocol ownership stays here: `offload_proto.h`, `clip_meta.h`, `frame_pair.h`, `offload_sim`.
Lake pins a droplet-device commit (`CONFORMANCE.md`), vendors nothing, and its CI builds
`offload_sim` from that commit and runs the conformance suite over a pipe (exactly
`PipeTransport` in the Python tool). A protocol change is therefore a firmware PR plus a Lake PR
that bumps the pin.

### 5.4 Device I/O

| Need | Choice | Notes |
|---|---|---|
| Vendor bulk transport | `nusb` 0.2.9 (pure Rust, async, no libusb): WinUSB on Windows, IOKit on macOS, usbfs on Linux | 167 dependants (probe-rs, packetry); on Windows a composite device's interfaces may not be ready at the hotplug `Connected` event: retry with a short delay (documented caveat) |
| Hotplug | `nusb::watch_devices()` on all three OSes, filtered by VID/PID and serial | drives the "Droplet connected" state within a second |
| Serial (SMP update, Phase 2) | `serialport` 4.10 + `mcumgr-toolkit` 0.20 (Oct 2026: serial/USB-CDC, MCUboot upload, activate, reboot) | `droplet_smp.py` is the reference and its tests the acceptance |
| Windows | WinUSB bound automatically from the firmware's MS OS 2.0 descriptors; CDC-ACM to `usbser.sys` | no driver, no Zadig, no INF |
| macOS | Developer ID + Hardened Runtime, **not** App Sandbox: no USB entitlement needed | App Store distribution would need the sandbox and the `device.usb` entitlement: not planned |
| Linux | udev rule from `firmware/host/70-droplet.rules` (`uaccess`, ModemManager ignore); `.deb`/`.rpm` install it; AppImage offers *Install device rule* with `pkexec`; Flatpak later through the USB portal (`--usb=vnd:...+dev:...`, xdg-desktop-portal ≥ 1.19) once `nusb` takes portal file descriptors (unverified today) | |
| Simulator | A Rust simulator in `lake-device` with the same faults as `offload_sim` (cable pull after N bytes, one corrupted chunk, read limit, rollover pair, approximate boots, status faults) for unit tests and UI development; the firmware's `offload_sim` for conformance | |
| Protocol client | Port of `droplet_sync.py`: request/response framing, resync past stale responses, 64 kB chunks halving to 4 kB after a link loss, CRC per chunk, resume from the partial file, time sync first, boot clock per serial, rollover seam, approximate-time rename | the Python test matrix (`test_droplet_sync.py`, `soak.py`) is ported as the acceptance suite |

### 5.5 Audio

| Need | Choice | Why |
|---|---|---|
| Opus decode | `opus` 0.4 (safe bindings over bundled libopus) | The proven path; pure-Rust decoders (`opus-decoder` 0.1, Mar 2026) are too new; Symphonia 0.6 has no native Opus ("not soon") |
| Other formats for import | Symphonia (wav, flac, mp3, aac/m4a, ogg, mkv/mp4 demux) + `symphonia-adapter-libopus` | in-process, no ffmpeg; ffmpeg used only if present for the long tail |
| Playable file | `audio.ogg`: one Ogg Opus file carrying **both mics without re-encoding** (channel mapping family 1, two mono streams, RFC 7845 §5.1.1) | one attachment per memory, lossless, L/R identity preserved; if a target player cannot handle family 1, the exporter writes two mono files like the reference tool (test both in L2) |
| Gain | OpusHead output gain as the reference tool (+18 dB today; the r2 audio review proposes 12 dB + a limiter for s16 paths): decided by the bench in L2 | coded audio unchanged either way |
| Playback | Decode in Rust, play with `rodio` 0.23 / `cpal` 0.18 | WKWebView plays Ogg Opus only from macOS 15.4 (unverified) and WebKitGTK depends on host GStreamer plugins: HTML5 `<audio>` is not "always works" |
| Waveform | min/max peaks per bucket computed at decode, drawn to a canvas | cheap, cached in `peaks.bin` |
| ASR input | 16 kHz PCM, no resampling; loudness normalisation (`ebur128` 0.1) to a fixed target; wearer EQ (+4 dB shelf above 3 kHz) on wearer segments; channel strategy (L, R, L+R, per-segment pick) chosen by the bench | §2.6 |
| Denoise | DeepFilterNet3 (Rust `df` crate) available as an ablation, off by default | modern ASR models are trained on noise; a denoiser can remove cues (bench decides) |

### 5.6 Transcription engines and models

**Proposed: an `Engine` trait; sherpa-onnx with NVIDIA Parakeet TDT 0.6B v3 as the default on
every OS; whisper.cpp with Whisper large-v3-turbo as the second engine (99 languages, GPU); the
bench decides per language and hardware; new models are a manifest entry, not a release.**

State of the field (Appendix A1; English short-form WER from the Open ASR Leaderboard, two 2026
snapshots disagree by ≈ 0.3 points so rank is noise; everything open is within one point):

| Model (date) | Size | Languages | Licence | Word times | WER | CPU reality | Rust route | Verdict for Lake |
|---|---|---|---|---|---|---|---|---|
| **Parakeet TDT 0.6B v3** (Aug 2025) | 0.6 B | 25 European, auto language ID | CC-BY-4.0 | yes | 6.2–6.3; MUSAN noise 0–10 dB: 6.7 | int8: **28–33× real time on an Apple M2, 42× on an 8-core Zen 5**, 0.67 GB weights; ≤ 24 min per pass (chunked by VAD) | official `sherpa-onnx` crate 2.0.1 (Oct 2026); `parakeet-rs` 0.3.5 (ort); ggml via transcribe.cpp (no Rust binding) | **Default.** The only model that is top-tier, multilingual, timestamped and ~10× faster than Whisper turbo on CPU |
| Whisper large-v3-turbo / large-v3 (2024) | 0.8 / 1.55 B | 99 | MIT | segment; word via DTW | ≈ 7.3 / 7.2 | ≈ 3× real time on an M1 Max CPU int8; Metal/CUDA/Vulkan/CoreML through whisper.cpp 1.9.5 (`whisper-rs` 0.16) | yes | **Second engine**: languages outside Parakeet's 25, the robustness reference, GPU users |
| Qwen3-ASR 0.6B / 1.7B (Jan 2026) | 0.6 / 1.7 B | 30 + 22 dialects | Apache-2.0 | separate forced aligner (11 languages) | 6.2 / 5.4–5.8 | LLM-decoded: ≈ 1× real time on a 4-core CPU | sherpa-onnx int8, llama.cpp GGUF | Bench candidate for non-European languages; too slow for the default |
| Voxtral Mini 4B Realtime (Feb 2026) / Mini 3B (2025) | 4 / 3 B | 13 / 8 | Apache-2.0 | not stated | best open on de/fr/it/es/pt (Small 24B: 3.7); AMI meetings 15–17 | GPU-class; llama.cpp streaming since Oct 2026, mistral.rs | yes | Bench candidate for the GPU tier on European languages |
| Granite Speech 5.0 2B (Oct 2026), 470M TurboCTC (Aug 2026) | 2 B / 0.47 B | 6 / English | Apache-2.0 | 4.1 2B-Plus: word times + speaker attribution | 5.7 / 6.4 | 470M is extremely fast (CTC) | llama.cpp GGUF (2B); ggml (470M) | Watch; the speaker-attributed 2B-Plus is interesting for Phase 2 |
| Cohere Transcribe 2B (Mar 2026) | 2 B | 14 | Apache-2.0 (gated form) | no | 5.4–5.8 | "eager to transcribe non-speech", needs VAD | sherpa-onnx, parakeet-rs | Bench candidate, no timestamps is a real cost |
| Canary 1B v2 / Canary-Qwen 2.5B | 1 / 2.5 B | 25 / English | CC-BY-4.0 | yes (NeMo) | – / 5.6–5.9 | NeMo-only for Canary-Qwen | sherpa-onnx (Canary) | Bench only |
| Moonshine v2 (Feb 2026) | 34–245 M | English | MIT | not stated | 6.65 (medium) | tiny, streaming | sherpa-onnx | Not needed (no live use) |
| Kyutai STT, Omnilingual ASR (1600 languages), Nemotron 3.5 (34B MoE), VibeVoice-ASR 9B | | | | | | GPU-class or niche | | Not for v0 |
| Apple SpeechAnalyzer (macOS 26) | OS | ≈ 30 locales | OS | yes | 2.1 % LibriSpeech clean vs Whisper small 3.7 (read speech only, Jul 2026 test) | ≈ 3× faster than Whisper small on an M2 Pro; no diarization; macOS only | FFI | Optional third engine on macOS in Phase 2 if the bench likes it on far-field audio |

Two findings that shape the design: **denoising before ASR hurts** modern models in the two
2025–26 studies found (MetricGAN+, SAM-Audio), so enhancement stays an ablation; and sherpa-onnx
2.0 ships hotword/contextual biasing, Silero VAD v6, punctuation, and VoxLock target-speaker
isolation in one C library, which is why it is the primary backend rather than a hand-assembled
ONNX graph.

Engine contract (`lake-ml`): `transcribe(pcm16k, language_hint, vocabulary) → words with times
and confidences`, `supports_word_times`, `languages`, `memory_estimate`; engines are discovered
from the manifest, loaded lazily, unloaded under memory pressure; every transcript records engine,
model, quantisation and version.

### 5.7 VAD, diarization, speakers, the wearer

| Function | Choice | Alternatives weighed | Notes |
|---|---|---|---|
| VAD | Silero VAD v6.2 (MIT, 16 kHz ONNX, via sherpa-onnx) | TEN VAD (Apache-2.0, faster, slightly lower self-reported quality) | drives chunking, speech ratio, and the shape features |
| Diarization | **`speakrs` 0.7** (Rust, Oct 2026): a native port of pyannote community-1 (CC-BY-4.0), CPU/CoreML/CUDA, DER on VoxConverse 7.1 vs pyannote's 7.2 | sherpa-onnx pipeline (segmentation 3.0 MIT + 3D-Speaker/NeMo embeddings + clustering, no published DER); NVIDIA Sortformer v2.1 (streaming, NVIDIA licence, via parakeet-rs); Nemotron 3 Diarization (Sep 2026, the accuracy leader, GPU-only, OpenMDW licence) | speakrs first, sherpa-onnx as the fallback if its CPU speed disappoints (unreported); the bench reports DER on AMI and the lanyard corpus |
| Speaker embeddings | the diarizer's own (community-1) for clustering; stored per confirmed person | WeSpeaker/ECAPA ONNX in sherpa-onnx | enrolment = the user confirming "that's Anna" on three segments |
| **Wearer ("You")** | three cues fused per segment: (1) **two-mic cue**, GCC-PHAT delay and inter-mic level difference, wearer expected at ≈ +1.7 samples and ≈ +1.3 dB on MIC1 (audio review); hearing-aid own-voice detectors use 2.5 dB (low band) to 7.5 dB (3–4 kHz) gaps as the decision band, so thresholds are learned from confirmations; (2) **enrolment**: the user's voice embedding from a 30 s confirmation; (3) **level**: the wearer is the loudest source | the literature has body-worn 3-mic DOA arrays (Basu, ISWC 2000) and power-level-difference VADs, but no chest-worn two-mic study: Lake validates this on hardware (Phase 2, BRINGUP §6's TDOA test) | Phase 1 ships (2) + (3) and the (1) code path against synthetic delays; the real thresholds come from the first boards |
| Speaker-attributed ASR | not in v0 (Granite 4.1 2B-Plus, MOSS-Transcribe-Diarize and Nemotron 3.5 do it in one model but are GPU-class or English-only) | | re-evaluate in Phase 2 |

### 5.8 Categorization, enrichment and on-device learning

**Proposed: three tiers, the first two always on, the third optional; learning is instant and
needs no training run.** Verified landscape, November 2026 (Appendix A3).

| Tier | What | Model | Cost | Learns from corrections how |
|---|---|---|---|---|
| 0 Shape | monologue / dialogue / group / one-sided (lecture, call) / media or ambient, from duration, speaker count, wearer talk fraction, speech fraction, overlap, time of day | none (features from §5.7) | 0 | thresholds re-fit from confirmed examples |
| 1 Meaning | category, tags, people and project mentions; a memory vector for semantic search | multilingual text embedding (default **Qwen3-Embedding-0.6B**, Apache-2.0, 32 k context, MMTEB 64.3; small option **snowflake-arctic-embed-m-v2.0**, 305 M, Apache-2.0, ONNX) through the `fastembed` crate (ONNX Runtime, CPU int8) + **GLiNER2** (205 M, Apache-2.0: zero-shot classification, entities and schema extraction in one CPU model) | seconds per memory on CPU | a **prototype / logistic-regression head over frozen embeddings**, re-fit in milliseconds on every correction; category descriptions written by the user are the zero-shot seed; after ≥ 8 examples per class a SetFit-style contrastive refit runs in the background |
| 2 Language | title, 2–3 sentence summary, action items, decisions, a constrained category suggestion | local LLM through llama.cpp (`llama-cpp-2`), default **Qwen3.5-4B** (Apache-2.0, ≈ 3 GB at Q4); alternatives Gemma 4 E4B (Apache-2.0 since Gemma 4; accepts audio input, interesting for Phase 2), Ministral 3 3B, Granite 4.1 3B | 5–12 tok/s CPU-only, 25–50 tok/s on Apple M-series; a 14-minute meeting summarised in about a minute on CPU | the last N corrections of the same category go into the prompt as few-shot examples; the user's category descriptions are the enum; output is JSON constrained by llama.cpp's JSON-schema grammar (keep schemas flat: nested `$ref` and `anyOf` with `properties` are unsupported, unknown keywords are skipped silently) |

Why not the LLM for everything: an 8 GB laptop cannot hold the model beside the ASR engine,
and tier 1 is enough for categories and search. Why no weight fine-tuning on device: there is
no evidence it beats a frozen embedding with a re-fit head below a few hundred examples, and it
would make corrections slow and opaque. Why not EmbeddingGemma or Jina v5: Gemma Terms and
CC BY-NC are not permissive licences (§5.13). Nobody in the open-source field does learned
categorisation on device today (§5.16), so this is Lake's distinguishing feature and it must be
measured (§6: accuracy before and after 20 corrections).

Other learning that needs no training: corrected words and names become a **vocabulary** that is
fed to the ASR engine (hotword boosting for transducer models, the initial prompt for Whisper);
confirmed speakers become **enrolments**; "You" confirmations tune the wearer-cue thresholds
(hearing-aid own-voice detectors use inter-mic level gaps of about 2.5 dB at low frequencies and
7.5 dB at 3–4 kHz as the decision band; our geometry predicts smaller gaps, so the threshold is
learned, not fixed).

Default categories (user decision §9): Meeting, Conversation, Note to self, Idea, Call, Talk or
lecture, Task, Other. Every category has a one-line description the user can edit; that text is
the zero-shot seed and the LLM's definition.

### 5.9 Search

FTS5 over transcript text (with the per-language tokenizer where SQLite offers one) and a vector
table over the tier-1 embeddings, merged by reciprocal rank fusion, in one box. Vectors live in
SQLite too (`sqlite-vec` 0.1.9, §5.1; brute force is enough below 100 k vectors) so the index stays one disposable file. Filters: date range,
category, person, device, "You said" vs "someone said". Results open the memory at the matching
time.

### 5.10 Vaults: Obsidian, Notion, Google Docs and the rest

**Proposed: Markdown with YAML properties is Lake's native export; Obsidian is served by files,
plus its CLI and URI; cloud vaults get opt-in one-way exporters that state what leaves the
machine.** Verified state, November 2026 (Appendix A4):

| Target | Cheapest reliable path | Notes |
|---|---|---|
| Obsidian (1.15, Nov 2026) | Write `<vault>/<folder>/<memory>.md` with properties; copy `audio.ogg` into the vault's attachments folder and embed it (`![[...]]`); append a line to the daily note through the official **CLI** (1.12+, `obsidian daily append`) or the URI (`obsidian://new?...&append`); ship a `Lake.base` so the **Bases** view (table/cards/kanban) over `lake:` tagged notes works out of the box | Property rules: flat YAML only, one type per name across the vault, `tags` must be a list, dates `YYYY-MM-DD` / `YYYY-MM-DDTHH:MM:SS`. A companion plugin is not needed for Phase 1 or 2; the community "Local REST API with MCP" plugin is a user option, not a dependency |
| Any Markdown folder (Logseq OG, Zettlr, iA Writer, a git repo) | Same exporter, template chosen per target (Logseq journals `journals/YYYY_MM_DD.md`, pages) | Logseq DB (2.0 beta, 2026) only imports Markdown one way; defer |
| Google Docs | Phase 1: export `.md`/`.docx` into a Drive-for-desktop synced folder (Docs opens Markdown natively since 2024, no OAuth, no verification). Phase 2: optional direct creation through `documents.create` with the `drive.file` scope only (non-sensitive, no third-party security assessment), loopback OAuth with PKCE | Any broader Drive scope triggers verification and a 100-user cap on unverified apps: never |
| Notion | Phase 2: opt-in one-way export with the user's internal-integration token (API version 2026-03-11, data sources, 180 req/min on Free), one data source chosen by the user, audio attached through the file-upload API within plan limits | Notion has no local API; the exporter is labelled *sends this memory's text and audio to Notion* and never reads back |
| Apple Notes (macOS) | A shipped Shortcut (*Lake to Notes*: Markdown → rich text → create note with attachment), run from a hook with `shortcuts run` | AppleScript can only make HTML notes without attachments |
| Joplin | Local Data API (`127.0.0.1:41184`, token from the Web Clipper settings): `POST /notes`, `POST /resources` for the audio; shipped as a hook example | |
| Bear, Anytype, Capacities, Reflect | Bear `x-callback-url` (no token); Anytype local API (bearer key after a challenge); Capacities and Reflect are cloud APIs, hook examples only, labelled as such | |

Export design: one Tera template per target in `lake.toml` (users edit the note shape without
code); properties written by default: `lake_id`, `date`, `duration`, `category`, `tags`, `people`,
`device`, `consent`, `source_audio`; the body has the summary, the action items as `- [ ]` tasks,
then the transcript with speaker labels and `HH:MM:SS` anchors. Export is a pipeline stage with
its own retry and a *Re-export* button; Lake never edits a note the user has changed (it writes a
new version beside it and says so).

### 5.11 Extensibility: hooks, CLI, config, plugins, MCP

**Proposed: three layers, in the order users meet them.**

1. **Hooks directory** (Phase 1). `~/Lake/hooks/<event>/` with `on-copy`, `on-transcript`,
   `on-memory`, `on-export`, `on-device-connected`. Every executable in the directory runs,
   run-parts style, with the event as JSON on stdin (`event`, `memory_id`, `memory_dir`,
   paths of `transcript.json` and `memory.md`, device serial) and `LAKE_*` environment
   variables; exit 0 with JSON on stdout merges fields back (tags, category, extra properties);
   exit 2 vetoes the export of that memory with the stderr text shown in the app; anything else
   is a logged, non-blocking error. Per-script timeout (60 s default), scripts run in parallel
   per event, never downloaded by Lake, and listed in Settings so the user sees what runs. This
   follows the contract Claude Code's hooks use, which people already know.
2. **CLI and config** (Phase 1). `lake` does everything the GUI does (`sync`, `import`,
   `transcribe`, `export`, `search`, `reindex`, `doctor`, `bench`, `device status|preroll|led`),
   with `--json` output, so cron, Shortcuts, Automator, Hammerspoon, systemd timers and shell
   scripts are all integrations. `lake.toml` holds models, language, categories with their
   descriptions, channel strategy, export templates and the device policy.
3. **In-process plugins** (Phase 2). Extism (1.41, October 2026, Wasmtime 49) hosts WebAssembly
   plugins written in any language with a hard sandbox: memory cap, timeout, no network unless
   `allowed_hosts` says so, no files unless `allowed_paths` says so. Plugin points are the
   pipeline stages (a custom classifier, a custom summariser, a custom exporter). Lua or JS
   embedding is not planned; embedding Python in a shipped app is rejected (packaging quirks,
   size); scripts that want Python call the user's own interpreter through a hook.

**MCP server** (Phase 2, off by default). `lake mcp` serves search, read and list tools over
stdio (spec 2026-07-28, `rmcp` 3.8) so an assistant on the user's machine can answer "what did
Tom say about the gasket?". When the client is a cloud model (Claude Desktop, ChatGPT desktop),
the transcript text leaves the machine with each answer, so the switch is labelled *Share
memories with an AI assistant* with a per-category scope, and the first-run text says exactly
that. A `.mcpb` bundle makes the Claude Desktop install one click.

### 5.12 Packaging, signing, updates, models

| Item | Plan | State of the world (Nov 2026) |
|---|---|---|
| macOS | Universal `.dmg` (arm64 + x64), Developer ID, Hardened Runtime, notarized; Homebrew cask once stable | Apple Developer Program $99/yr; Homebrew disabled unsigned/un-notarized casks in Sept 2026; macOS 26 is the last Intel release, so x64 is supported but not a priority |
| Windows | NSIS + MSI, signed | Azure Artifact Signing (ex Trusted Signing, GA Jan 2026): individuals US/Canada only, organisations in the EU and more, Basic tier ≈ $10/month (price unverified); SignPath Foundation signs open-source builds for free with "SignPath Foundation" as publisher; SmartScreen reputation is per certificate, so expect warnings at first |
| Linux | AppImage (+ updater), `.deb`, `.rpm` (install the udev rule); Flatpak/Flathub in Phase 2 | the Tauri updater does not update deb/rpm/Flatpak: those use their package managers |
| Updates | `tauri-plugin-updater` 2.14: signed static manifest on GitHub Releases; opt-in check; never silent | Sparkle 2.10 is the alternative for a native macOS shell |
| CI | GitHub Actions matrix: `macos-26` (arm64), `macos-26-intel`, `windows-2022`, `windows-11-arm`, `ubuntu-24.04`, `ubuntu-24.04-arm`; all free on a public repository; release workflow holds the signing secrets | |
| Models | `models/manifest.toml`: name, URL (Hugging Face + a GitHub Releases mirror), SHA-256, size, licence; downloaded on first run with a resumable downloader; verified before load; an offline "model pack" zip for air-gapped installs; no weights in git | |
| ML native libraries | sherpa-onnx and ONNX Runtime as prebuilt dynamic libraries per OS/arch; whisper.cpp built by `whisper-rs` with Metal (macOS), Vulkan (Windows, Linux) and optional CUDA; **CPU is always built and always works**, GPU is detected at run time | |
| Sizes | app ≈ 40–60 MB with the ML libraries; default models ≈ 1.5 GB (ASR int8 0.7 GB, embedding model ≈ 0.6 GB, diarization ≈ 0.1 GB, VAD and GLiNER2 small); LLM tier +3 GB on demand | |

### 5.13 Licensing

**Proposed: Apache-2.0 for every Lake crate and the app; models only under permissive terms by
default.** Apache-2.0 gives a patent grant, is compatible with every engine Lake links
(whisper.cpp MIT, llama.cpp MIT, sherpa-onnx Apache-2.0, ONNX Runtime MIT, Tauri MIT/Apache-2.0,
libopus BSD) and with distribution through Homebrew, winget and Flathub. GPL-3.0 would keep forks
open at the cost of excluding some reuse and complicating future native shells; it is the user's
call (§9). Screenpipe's 2026 move from open source to a commercial licence after adoption is the
outcome a clear licence from the first commit prevents.

Model licences the default manifest allows: Apache-2.0, MIT, BSD, CC-BY-4.0 (Parakeet; attribution
in the About box). Not default: Gemma Terms (EmbeddingGemma), CC BY-NC (Jina v5), Llama Community
licence, NVIDIA Open Model Licence. Users can add any model to the manifest for themselves.

### 5.14 Privacy and security model

| Topic | Rule |
|---|---|
| Network | No outbound connection unless the user starts one: model downloads (on request, SHA-256 pinned, from the manifest's hosts only), update check (opt-in toggle, signed manifests), integrations (each a separate switch with a sentence saying what leaves the machine). `docs/NETWORK.md` lists every host Lake can ever contact; Settings shows the last connections made |
| Telemetry | None. Crash reports are written to the local log; the user can attach them to an issue by hand |
| Untrusted input | Device bytes and imported files are parsed by Rust with explicit bounds; protocol and container parsers are fuzzed in CI (`cargo-fuzz`); audio decoders are in-process libraries (libopus, Symphonia), ffmpeg is never required and only used if the user installs it for exotic containers |
| At rest | The library is plain files; v0 relies on FileVault / BitLocker / LUKS and says so in onboarding. App-level encryption (age or SQLCipher) is a Phase 2 option if testers ask; it costs the "plain files" property, so it stays optional |
| Secrets | Integration tokens (Notion, Google) in the OS keychain through the `keyring` crate, never in `lake.toml` |
| Hooks and plugins | Hooks run as the user with the user's privileges and are listed in Settings; Lake never downloads a hook. WASM plugins are sandboxed (no network, no files, memory and time caps unless the manifest grants them) |
| Updates | Signed (minisign) manifests over HTTPS; the public key is in the binary; reproducible builds are a goal, not a Phase 1 gate |
| People data | Speaker embeddings and enrolments are local files under `learned/`, opt-in, deletable per person; exports never include embeddings; names are redacted in exports if the user turns *Hide other people's names* on |
| Delete everything | One action that removes the library, the index, learned data and models, and lists the exports Lake made (vault paths, Notion pages) so the user can delete those too; optionally wipes the Droplet |

### 5.15 Consent and recording law (product stance, not legal advice)

The wearer records other people. Products in this space (Limitless, Bee, Plaud, Omi) put the
duty of notice and consent on the wearer, give a visible recording indicator (Droplet's LED
flashes while recording, D28) and let the wearer delete anything. Law varies: one-party consent
federally in the US with about a dozen all-party states; criminal penalties for covert recording
in Germany and France; a narrow household exemption under GDPR with a right to erasure; a
California bill on wearable recorder indicators was pending a veto decision in September 2026
(verify before shipping there). Lake's stance:

- onboarding states the wearer's responsibility in two sentences and links the user guide;
- every memory carries a `consent` property (*announced*, *one-party*, *unknown*) the user can set
  once per person or per memory; exports include it;
- a retention setting (*keep audio for N days, keep transcripts*) and per-person deletion;
- nothing in Lake identifies a person automatically across memories unless the user named that
  voice.

### 5.16 Prior art (what to learn from, what not to repeat)

| Project | Stack | Engines | Categorisation | Licence, state (Nov 2026) | Lesson |
|---|---|---|---|---|---|
| Hyprnote (now "anarlog") | Tauri 2 + React + Rust crates + SQLite | on-device Apple models, Whisper, cloud STT optional, LLM via own key or Ollama | summaries, no categories | MIT, 9.8k stars; team pivoted | Same stack as proposed, proves it ships; summaries not local by default is the anti-pattern |
| Meetily | Tauri + Rust + Next.js | whisper.cpp, Parakeet ONNX | Ollama/cloud summaries; speaker ID paywalled | MIT community edition, 32k stars | Open core splits trust; keep speakers free |
| Vibe | Tauri + Rust | whisper.cpp, Parakeet TDT v3 | optional Claude/Ollama summaries | MIT, 8k stars | Model manager and GPU builds worth reading |
| Screenpipe | Rust + Tauri, SQLite FTS5, REST, MCP | Whisper large-v3-turbo | "pipes" (scheduled agents) | source-available commercial licence since 2026 | A licence change after adoption is what Lake's Apache-2.0 avoids |
| Omi | Flutter app, FastAPI backend | cloud STT, cloud LLM | fixed category enum from one LLM pass | MIT, 14k stars | The category schema (title, overview, category, action items, events) is a good minimum; the cloud dependency is the opposite of Lake |
| Buzz, Scriberr, Whishper | Python / Go | Whisper family | summaries via LLM | MIT / AGPL; Scriberr paused | File transcribers, no memory model |
| Limitless (Meta), Bee (Amazon), Plaud | closed | cloud | cloud | pendant sales ended / relaunched | Enrolment-based own-voice detection and a visible recording indicator are the two ideas to keep; everything else is cloud |

### 5.17 Tooling and testing

| Area | Choice |
|---|---|
| Toolchains | `mise` pins Rust, Node and pnpm; `just` runs the recipes (`just dev`, `just test`, `just bench`, `just bundle`); Tauri CLI for bundles |
| Quality gates | `cargo clippy -D warnings`, `cargo fmt`, `eslint` + `tsc --noEmit`, `cargo deny` (licences and advisories), `cargo-fuzz` targets for the DRQ1 parser, the DRP1 reader and the Ogg writer |
| Tests | Rust unit tests per crate; `insta` snapshots for `memory.md` and exporter output; the Rust simulator for device scenarios; the firmware `offload_sim` conformance job; fixture libraries for migrations and `reindex`; Vitest for UI logic; Playwright against the Vite dev server with a mocked core; `tauri-driver` smoke on Linux and Windows; a manual per-OS checklist for the device path until boards exist |
| Benchmarks | `bench/` (Python): WER (`jiwer`), DER (`pyannote.metrics`), category accuracy, RTF and RSS; nightly subset in CI, full run before a release; results committed as `bench/REPORT.md` |
| Documentation | `docs/` in the Lake repository: ARCHITECTURE, FORMATS (DRP1, transcript.json, memory.json, memory.md), PRIVACY, NETWORK, HOOKS, adr/ (one file per decision, the tables in this document become the first ADRs) |
| Process | the methodology of this repository carries over: bounded milestone briefs, one owner, an acceptance command, short reports, commit at every green checkpoint, no history rewrites |

## 6. Benchmark plan (starts in Phase 0, runs for the life of the project)

The claim "most accurate on-device transcription" is only true against a corpus that sounds like
Droplet. Lake carries a benchmark harness (`bench/`, Python, dev-only) from the first milestone.

| Element | Plan |
|---|---|
| Codec emulation | Every corpus file is passed through the firmware's encoder on the host (`pair_encoder` via `offload_sim`'s build, 16 kHz, CELT 40 kbit/s CBR, 80 Hz HPF) and back through the Lake decode path, so models see what the device produces. Clean references are kept for ablation |
| Corpora | AMI meeting corpus (far-field headset and array mixes, CC-BY-4.0): multi-speaker, overlap; Common Voice (multilingual, CC0): short utterances in the team's languages; Earnings-22 / TED-LIUM (long form); CHiME-6-style noisy dinner-party audio if licence allows; **own recordings**: a phone on a lanyard at chest height, quiet room, café, walking outdoors, two and four talkers, with a reference transcript (Phase 0/1), replaced by real Droplet captures in Phase 2 |
| Metrics | WER per language and per condition (wearer vs others, quiet vs noisy); DER and speaker-count error; wearer-detection precision/recall; category accuracy against a labelled set of 200 memories; title/summary rated on a 1–5 rubric by two people; real-time factor and peak RSS per engine per machine |
| Hardware matrix | Apple M1 8 GB, Apple M3/M4 16 GB, x86 8-core without GPU, x86 with an NVIDIA GPU, a Linux laptop; CPU-only numbers are the ones that gate defaults |
| Ablations | channel strategy (L, R, L+R, per-segment pick); normalisation and wearer EQ; DeepFilterNet3 denoise on/off; Whisper initial prompt / Parakeet hotwords with the user vocabulary; int8 vs fp16 |
| Output | `bench/REPORT.md` regenerated by CI nightly on a fixed subset; the full run before every release; the model manifest's default changes only with a report |

## 7. Phase 1: MVP scope and milestones

Scope: macOS (arm64 + x64), Windows (x64; arm64 if the runners allow), Linux (x64). Core loop
end to end against the simulator and imported files, with the device path ready for the first
board. Minimal feature set: sync, import, transcribe, speakers with "You", categories tiers 0–1,
search, library, Markdown/Obsidian export, hooks, CLI, tray, updater. The LLM tier ships behind
a flag. Everything shared is in Rust; the per-OS surface is packaging, the device access
prerequisites and design tokens.

Milestones follow the repository's methodology: one owner, one acceptance command, a report of
at most fifteen lines.

| Milestone | Deliverable | Acceptance |
|---|---|---|
| L0 Skeleton | `lake` repository: Cargo workspace (`lake-core`, `lake-device`, `lake-audio`, `lake-ml`, `lake-export`, `lake-cli`), `apps/desktop` (Tauri 2 + React), `bench/`, CI matrix on the four runner types, licence, CONTRIBUTING, ADR folder | `cargo test` and `pnpm test` green on macOS, Windows, Linux runners; an unsigned dev bundle opens a window on each |
| L1 Device | DRQ1 client over `nusb` and over a pipe; hotplug; time sync; clock correction; copy with resume and CRC; Rust simulator with fault injection; conformance run against the firmware's `offload_sim` from a pinned droplet-device commit | the ported `soak.py` scenario (cable pulled on 30 % of links, corrupted chunk, read limit, rollover, approximate boots) passes; packets pulled are byte-identical to the Python tool's |
| L2 Audio | DRP1 → PCM, `audio.ogg` (lossless repackaging), peaks, loudness, wearer EQ, file import (wav, flac, mp3, m4a, ogg, opus, mp4/mkv audio tracks), *Emulate Droplet audio*, native playback | decoded samples match the reference tool's Ogg output within codec determinism; a 4 h clip decodes under 1 GB RSS |
| L3 ASR | `Engine` trait; sherpa-onnx backend (Parakeet TDT 0.6B v3 int8, with VAD); whisper.cpp backend (large-v3-turbo, Metal/Vulkan/CUDA when present); model manager with manifest, SHA-256, resumable download; `bench` v1 | WER table on the codec-emulated corpus published in `bench/REPORT.md`; 1 h of audio in < 5 min on an M1 8 GB CPU-only with the default |
| L4 Speakers | diarization backend, wearer cue (TDOA/ILD), wearer enrolment, local speaker ids, `transcript.json` v1 | DER and wearer precision/recall in the report; "You" correct on ≥ 90 % of wearer segments in the lanyard corpus |
| L5 Library + CLI | memory directories, SQLite index (FTS5 + vectors), `reindex`, `memory.md`, Obsidian/Markdown exporter with templates, hooks v1, full CLI | `lake reindex` reproduces the index byte-for-byte on the fixture library; hook examples run on all three OSes |
| L6 GUI | onboarding, five-state status, list and detail, player with speaker-coloured waveform, inline corrections, settings (library, models, device policy, vault, hooks), tray/menu-bar agent, notifications, single instance, autostart | Playwright suite over the UI with a mocked core; manual script on each OS; accessibility pass with VoiceOver and NVDA |
| L7 Learning | tier 0 structural features, tier 1 embeddings + prototype classifier fed by corrections, vocabulary → hotwords, LLM tier behind a flag with constrained JSON output | category accuracy on the labelled set before and after 20 corrections, in the report |
| L8 Ship | signed/notarized dmg, signed msi, AppImage + deb/rpm, updater, udev helper, docs site, first tester build (file import only until boards exist) | a tester installs on each OS without reading a manual; update from L8.0 to L8.1 works unattended |

## 8. Phase 2 outlook (with hardware)

Tune both sides: measure real levels, the 2-mic cue, PDM L/R, the +18 dB vs 12 dB gain
question, clip-head behaviour; re-run the benchmark on real Droplet captures and refit defaults.
Then the product layer: firmware update from Lake (SMP port), device settings (preroll length,
LED), "Free up Droplet" flows, speaker naming across memories, people view, daily digest, Notion
and Google Docs exporters, Apple Notes and Logseq templates, WASM plugins, the opt-in MCP
server, encryption at rest if testers ask, Flathub, and the final visual design per OS. Output:
the v0 that ships with the prototype Droplets.

## 9. Decisions that need the user

| # | Question | Proposed default |
|---|---|---|
| 1 | Where Lake lives: a new public `droplet-audio/lake` repository, or `lake/` inside this one (then this repository must become public, or Lake is not open source) | New repository; Phase 1 starts there with a pinned droplet-device commit for the protocol and simulator |
| 2 | Licence: Apache-2.0 or GPL-3.0 (or MIT) | Apache-2.0 |
| 3 | Signing accounts: Apple Developer Program (Developer ID + notarization) and a Windows code-signing route; without them tester installs need manual overrides | Set up during L0–L2 so L8 is not blocked |
| 4 | Minimum hardware for the default experience | 8 GB RAM, 2019-or-later laptop, no GPU required; LLM tier at 16 GB |
| 5 | First benchmark languages beyond English | the languages the team speaks daily |
| 6 | Default device policy (§3.4) | keep clips until the Droplet is nearly full, then free copied ones |
| 7 | Default categories | Meeting, Conversation, Note to self, Idea, Call, Talk or lecture, Task, Other; all renameable, user-defined ones added freely |
| 8 | UI stack within Tauri: React (largest contributor pool) or Svelte 5 (less code) | React + TypeScript |
| 9 | App identity: bundle id (`audio.droplet.lake`), update manifest host (GitHub Releases), domain for the docs | as listed |
| 10 | A real USB PID for the device before testers (firmware item, Lake depends on it) | Nordic PID programme or pid.codes |

## 10. Proposed repository scaffold

```
lake/
  Cargo.toml                 workspace
  crates/
    lake-core/               domain, pipeline, jobs, library, index, config, hooks, exporters' trait
    lake-device/             DRQ1 protocol, nusb transport, pipe transport, simulator, SMP (P2)
    lake-audio/              opus/ogg, drp, decode, peaks, loudness, eq, playback
    lake-ml/                 Engine traits; backends: sherpa-onnx, whisper.cpp, llama.cpp, ort
    lake-export/             markdown/obsidian, docx, json; notion, gdocs (P2, opt-in)
    lake-cli/                the `lake` binary
  apps/desktop/
    src-tauri/               Tauri app (commands, events, tray, updater, autostart)
    src/                     React + TypeScript UI, tokens, locales
  bench/                     Python harness, corpus manifests, codec emulation, REPORT.md
  models/manifest.toml       model names, URLs, SHA-256, licences, sizes (no weights in git)
  hooks/examples/            bash, python, node examples (Joplin, Apple Notes, Dropbox, webhook)
  docs/                      this document's successors: ARCHITECTURE, FORMATS, PRIVACY, NETWORK, adr/
  .github/workflows/         ci.yml (matrix), bench-nightly.yml, release.yml (signing)
```

The droplet-device side keeps the protocol headers and `offload_sim` as the source of truth; Lake
pins a commit in `crates/lake-device/CONFORMANCE.md` and its CI builds the simulator from it.

## Appendix A: research briefs (November 4, 2026)

Four briefs were produced by web research for this document; facts above cite them as A1–A4.
Items the research could not verify are marked in the text as "unverified". Version numbers come
from crates.io, npm and the projects' release pages on November 4, 2026.

### A1 On-device speech

- Open ASR Leaderboard snapshots: https://arxiv.org/html/2510.06961v4 (Mar 2026) and https://pinggy.io/blog/best_open_source_self_hosted_speech_to_text_models/ (Oct 2026); dataset JSON https://huggingface.co/api/datasets/hf-audio/open-asr-leaderboard/leaderboard
- Parakeet TDT 0.6B v3 https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3; CPU speeds and noise curves https://huggingface.co/moondream/parakeet-redux; int8 on an i7-12700KF https://github.com/mil-ad/parakeet-tdt-0.6b-v3-fastapi-openai
- Qwen3-ASR https://github.com/QwenLM/Qwen3-ASR and sherpa-onnx export https://k2-fsa.github.io/sherpa/onnx/qwen3-asr/export.html
- Voxtral Mini 4B Realtime https://huggingface.co/mistralai/Voxtral-Mini-4B-Realtime-2602; Voxtral Transcribe 2 https://mistral.ai/news/voxtral-transcribe-2/
- Granite Speech 5.0 470M https://huggingface.co/ibm-granite/granite-speech-5.0-470m-turboctc; Granite 4.1 https://www.marktechpost.com/2026/04/30/ibm-releases-two-granite-speech-4-1-2b-models-autoregressive-asr-with-translation-and-non-autoregressive-editing-for-fast-inference/
- Cohere Transcribe https://venturebeat.com/orchestration/coheres-open-weight-asr-model-hits-5-4-word-error-rate-low-enough-to-replace
- Nemotron 3.5 Transcribe in llama.cpp https://github.com/ggml-org/llama.cpp/pull/31471; Nemotron 3.5 ASR streaming https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b
- Moonshine v2 https://huggingface.co/UsefulSensors/moonshine-streaming-medium, https://arxiv.org/abs/2602.12241; Kyutai STT https://github.com/kyutai-labs/delayed-streams-modeling; Omnilingual ASR https://huggingface.co/facebook/omniASR-LLM-7B; distil-large-v3.5 https://huggingface.co/distil-whisper/distil-large-v3.5
- whisper.cpp 1.9.5 https://github.com/ggml-org/whisper.cpp/releases; whisper-rs https://docs.rs/crate/whisper-rs/latest
- sherpa-onnx 2.0.1 https://github.com/k2-fsa/sherpa-onnx/releases and crate https://docs.rs/sherpa-onnx; speaker diarization https://k2-fsa.github.io/sherpa/onnx/speaker-diarization/index.html; enhancement https://k2-fsa.github.io/sherpa/onnx/speech-enhancement/index.html
- ort 2.0 rc https://docs.rs/crate/ort/latest; ONNX Runtime 1.31 https://pypi.org/project/onnxruntime/1.31.0/; parakeet-rs https://docs.rs/crate/parakeet-rs/0.3.5; transcribe.cpp https://github.com/handy-computer/transcribe.cpp
- llama.cpp multimodal https://github.com/ggml-org/llama.cpp/blob/master/docs/multimodal.md; mistral.rs Voxtral https://ericlbuehler.github.io/mistral.rs/VOXTRAL.html
- Argmax SDK https://github.com/argmaxinc/WhisperKit/releases; Parakeet CoreML https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml; Apple SpeechAnalyzer test https://lyonesse.app/blog/apple-speech-api-benchmark.html, https://github.com/arraypress/swift-speech-transcriber
- pyannote community-1 https://huggingface.co/pyannote/speaker-diarization-community-1; speakrs https://docs.rs/crate/speakrs/latest; Sortformer v2.1 https://huggingface.co/nvidia/diar_streaming_sortformer_4spk-v2.1; Nemotron 3 Diarization https://huggingface.co/blog/nvidia/nemotron-diarization; DiariZen https://arxiv.org/abs/2509.26177
- Silero VAD https://github.com/snakers4/silero-vad/releases, https://github.com/snakers4/silero-vad/wiki/Quality-Metrics; TEN VAD https://github.com/TEN-framework/ten-vad; DeepFilterNet https://github.com/Rikorose/DeepFilterNet/releases; GTCRN https://github.com/Xiaobin-Rong/gtcrn
- Enhancement hurts ASR: https://arxiv.org/abs/2512.17562, https://arxiv.org/html/2603.04710, https://arxiv.org/pdf/2406.12699
- Whisper turbo CPU speed https://dev.classmethod.jp/articles/openai-whisper-large-v3-turbo-faster-whisper/, https://github.com/SYSTRAN/faster-whisper/issues/1030

### A2 Desktop frameworks, USB, packaging, audio, data

- Tauri 2.12 https://v2.tauri.app/blog/, https://github.com/tauri-apps/tauri/releases; Tauri 3 migration https://v3.tauri.app/start/migrate/from-tauri-2/ and CEF runtime https://v3.tauri.app/develop/cef/; Linux webview discussion https://github.com/orgs/tauri-apps/discussions/15546; Verso archived https://github.com/versotile-org/verso; updater https://v2.tauri.app/plugin/updater/
- Tauri vs Electron memory https://betterstack.com/community/guides/scaling-nodejs/tauri-vs-electron-vs-deno-vs-electrobun/; installer size anecdote https://dev.to/demonazgh/i-rewrote-my-electron-app-in-tauri-and-cut-the-installer-from-120mb-to-8mb-heres-what-actually-40lh
- Electron 45 https://releases.electronjs.org/, devices https://www.electronjs.org/docs/latest/tutorial/devices; Flutter FRB https://pub.dev/packages/flutter_rust_bridge; Dioxus https://github.com/DioxusLabs/dioxus/releases, Blitz https://github.com/DioxusLabs/blitz; Slint 1.18 https://slint.dev/blog/slint-1.18-released; Iced https://www.phoronix.com/news/Iced-0.14-Rust-GUI-LIbrary, a11y https://github.com/iced-rs/iced/issues/552; egui https://github.com/emilk/egui/blob/master/CHANGELOG.md; gpui-component https://github.com/longbridge/gpui-component/releases; Avalonia 12 https://avaloniaui.net/blog/avalonia-12; Qt 6.12 https://www.phoronix.com/news/Qt-6.12-LTS-Released; Compose https://github.com/JetBrains/compose-multiplatform/releases; Wails 3 https://github.com/wailsapp/wails/releases/tag/v3.0.0
- Shipping Tauri apps: GitButler https://github.com/gitbutlerapp/gitbutler, Yaak https://github.com/mountain-loop/yaak
- nusb https://docs.rs/nusb/latest/nusb/fn.watch_devices.html, https://github.com/kevinmehall/nusb/releases; mcumgr-toolkit https://docs.rs/mcumgr-toolkit/latest/mcumgr_toolkit/; node-usb https://node-usb.github.io/node-usb
- WinUSB automatic install https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/automatic-installation-of-winusb; macOS USB entitlement https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.usb; Flatpak USB portal https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Usb.html, permissions https://docs.flatpak.org/en/latest/sandbox-permissions.html, Flathub requirements https://docs.flathub.org/docs/for-app-authors/requirements
- Apple programs https://developer.apple.com/programs/; Intel sunset https://www.tomshardware.com/software/macos/macos-tahoe-is-the-last-release-for-intel-macs-apple-silicon-exclusivity-will-mark-end-of-hackintoshes; Homebrew 5 https://brew.sh/2025/11/12/homebrew-5.0.0/
- Azure Artifact Signing https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart, https://azure.microsoft.com/en-us/pricing/details/artifact-signing/, https://news.lavx.hu/article/microsoft-s-artifact-signing-rebrands-and-goes-ga-a-fully-managed-code-signing-service-for-windows-developers; SignPath Foundation https://signpath.org/terms; MSYS2 signing https://www.msys2.org/dev/code-signing/
- Sparkle https://github.com/sparkle-project/Sparkle/releases; Squirrel https://github.com/Squirrel/Squirrel.Windows; GitHub runners https://docs.github.com/en/actions/reference/runners/github-hosted-runners, https://github.blog/changelog/2026-08-20-windows-11-arm64-vs2026-image-generally-available; winget https://learn.microsoft.com/windows/package-manager/package/repository
- Audio crates: `opus`, `opusic-sys`, `opus-decoder`, `symphonia`, `symphonia-adapter-libopus` https://lib.rs/crates/symphonia-adapter-libopus, `rubato`, `ebur128`, `cpal`, `rodio`, `kira` (crates.io, Nov 4, 2026); browser Opus support https://caniuse.com/opus; wavesurfer.js (npm)
- rusqlite, sqlx (crates.io); sqlite-vec https://github.com/asg017/sqlite-vec/releases, https://docs.rs/sqlite-vec; lancedb, usearch (crates.io)

### A3 Local language models, embeddings, learning, prior art

- Qwen3.5 small https://artificialanalysis.ai/articles/qwen3-5-small-models; Gemma 4 https://the-decoder.com/?p=33933; Granite 4.1 https://datanorth.ai/news/ibm-releases-granite-4-1; Ministral 3 https://arxiv.org/abs/2601.08584; LFM2.5 https://aiweekly.co/alerts/liquid-ai-ships-lfm25-26b-agent-model-that-runs-on-device; Phi https://en.wikipedia.org/wiki/Phi_(language_model); gpt-oss https://docs.unsloth.ai/basics/gpt-oss, https://www.microcenter.com/site/mc-news/article/can-your-pc-run-gpt-oss-ai.aspx; Nemotron 3 Nano https://huggingface.co/blog/nvidia/nemotron-3-nano-efficient-open-intelligent-models; Qwen3.6 https://officechai.com/ai/qwen3-6-35b-a3b-benchmarks/
- Structured output benchmark https://interfaze.ai/blog/introducing-structured-output-benchmark; llama.cpp grammars https://github.com/ggml-org/llama.cpp/blob/master/grammars/README.md; Apple-silicon speeds https://github.com/ggml-org/llama.cpp/discussions/4167; CPU speeds https://deemwar-products.github.io/llama-cpu-benchmarks/article (page unavailable at fetch time; figures from a search snippet)
- Rust: `llama-cpp-2`, `mistralrs`, `candle-core`, `fastembed` (crates.io, Nov 4, 2026)
- Embeddings: Jina v5 https://jina.ai/news/jina-embeddings-v5-text-distilling-4b-quality-into-sub-1b-multilingual-embeddings/; F2LLM-v2 https://arxiv.org/abs/2603.19223; EmbeddingGemma https://huggingface.co/google/embeddinggemma-300m; nomic v2 https://huggingface.co/nomic-ai/nomic-embed-text-v2-moe; Arctic-embed v2 https://arxiv.org/abs/2412.04506; Model2Vec https://github.com/MinishLab/model2vec
- Learning from few examples: SetFit https://huggingface.co/blog/setfit; FastFit https://arxiv.org/abs/2404.12365; active few-shot https://arxiv.org/abs/2502.18782; Obsidian Auto Tagger https://www.obsidianstats.com/plugins/auto-tagger
- Zero-shot without an LLM: GLiClass https://huggingface.co/knowledgator/gliclass-base-v3.0; GLiNER2 https://arxiv.org/abs/2507.18546
- Prior art: Omi https://docs.omi.me/doc/how-omi-works/conversations-and-memories.md; Hyprnote https://github.com/fastrepl/hyprnote; Meetily, Vibe, Buzz, Scriberr, Whishper, Khoj, Screenpipe (GitHub pages, Nov 2026); Limitless acquisition https://www.engadget.com/ai/metas-latest-acquisition-suggests-hardware-plans-beyond-glasses-and-headsets-212930339.html
- Episodes and own voice: ES-Mem https://arxiv.org/abs/2601.07582; SeCom https://arxiv.org/abs/2502.05589; CASTLE / NTCIR Lifelog https://arxiv.org/abs/2503.17116; body-worn array https://alumni.media.mit.edu/~sbasu/papers/iswc00.pdf; single-mic own-voice https://arxiv.org/abs/2603.02724; MutterMeter https://arxiv.org/abs/2511.07493; Ego4D wearer VAD https://arxiv.org/abs/2306.10608; hearing-aid own-voice patent US 10,142,745

### A4 Vaults, extensibility, consent

- Obsidian changelog https://obsidian.md/changelog/, properties https://obsidian.md/help/Editing+and+formatting/Properties, Bases syntax https://obsidian.md/help/bases/syntax, URI https://obsidian.md/help/Extending+Obsidian/Obsidian+URI, CLI https://obsidian.md/help/cli, Local REST API https://github.com/coddingtonbear/obsidian-local-rest-api, audio plugins https://community.obsidian.md/plugins/whisper, https://community.obsidian.md/plugins/quick-voice-note, https://community.obsidian.md/plugins/smart-connections
- Notion changelog https://developers.notion.com/page/changelog, limits https://developers.notion.com/reference/request-limits, files https://developers.notion.com/guides/data-apis/working-with-files-and-media, auth https://developers.notion.com/docs/authorization, offline https://www.notion.com/releases/2025-08-19
- Google native-app OAuth https://developers.google.com/identity/protocols/oauth2/native-app, scopes https://developers.google.com/workspace/drive/api/guides/api-specific-auth, documents.create https://developers.google.com/workspace/docs/api/reference/rest/v1/documents/create, verification https://support.google.com/cloud/answer/15549945, https://support.google.com/cloud/answer/13464321, Markdown in Docs https://workspaceupdates.googleblog.com/2024/07/import-and-export-markdown-in-google-docs.html
- Logseq split https://logseq.io/p/e3YDyX5AYr, https://discuss.logseq.com/t/whats-new-with-logseq-db-may-16th-2026/35020; Apple Shortcuts CLI https://support.apple.com/guide/shortcuts-mac/run-shortcuts-from-the-command-line-apd455c82f3f/mac; Joplin API https://joplinapp.org/help/api/references/rest_api/; Anytype https://doc.anytype.io/anytype/features/local-api; Capacities https://developers.capacities.io/api/overview; Bear https://bear.app/faq/x-callback-url-scheme-documentation/
- Hooks contract reference https://code.claude.com/docs/en/hooks; Extism https://github.com/extism/extism/releases, manifest https://docs.rs/extism-manifest/latest/extism_manifest/struct.Manifest.html, adoption https://qconlondon.com/presentation/mar2026/designing-language-agnostic-plugin-systems-webassembly-and-extism; WASI 0.3 https://bytecodealliance.org/articles/WASI-0.3, https://wasi.dev/releases; Zed extensions https://zed.dev/docs/extensions/developing-extensions; python-build-standalone quirks https://gregoryszorc.com/docs/python-build-standalone/main/quirks.html
- MCP spec https://modelcontextprotocol.io/specification/2026-07-28, versioning https://modelcontextprotocol.io/specification/versioning, bundles https://github.com/modelcontextprotocol/mcpb, rmcp (crates.io)
- Consent and law: Limitless https://help.limitless.ai/en/articles/13004190, https://developers.limitless.ai/privacy; Bee https://www.techrepublic.com/article/news-amazon-bee-frontier-eclipse-workplace-consent/, https://www.geekwire.com/2026/amazons-new-bee-ai-devices-have-a-bystander-problem-says-former-aws-security-engineer/; Omi https://docs.omi.me/doc/info/Privacy; Plaud in Germany and France https://thenextweb.com/news/plaud-one-4g-earbuds-recording-germany-france-criminal-law; California SB 1130 https://calmatters.digitaldemocracy.org/bills/ca_202520260sb1130; RCFP recording guide https://www.rcfp.org/reporters-recording-guide/; GDPR https://eur-lex.europa.eu/eli/reg/2016/679/oj
