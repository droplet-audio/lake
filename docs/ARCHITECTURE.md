# Architecture (as built)

See docs/PHASE0.md for the reasoning. This file tracks what exists.

```
apps/desktop/src          React UI: views, tokens, strings; talks to the backend only through docs/UI-API.md
apps/desktop/src-tauri    Tauri 2 backend: commands, one worker thread, events
crates/lake-cli           `lake`: the same core from a terminal
crates/lake-ml            engines: sherpa-onnx (Parakeet/Whisper/Moonshine + Silero VAD), classifier, enricher, model manager
crates/lake-core          memory + transcript model, library, SQLite index, pipeline, markdown, export, hooks, edits
crates/lake-audio         decode (Symphonia, libopus), resample, peaks, normalise, microphone capture (cpal)
```

## Pipeline

`import_file` → `copy` (source into the memory dir) → `decode` (peaks, duration) → `transcribe`
(16 kHz mono, RMS-normalised, VAD regions, recogniser) → `enrich` (classifier + enricher) →
`write` (memory.md, index) → `export` (optional, never fatal) → `hooks` (on-memory). Stage
states live in `memory.json`; `process(dir)` runs whatever is not done.

## Library

```
<library>/lake.toml, lake.sqlite, memories/YYYY/MM/DD/<stamp>-<ulid>/, learned/, models/, hooks/<event>/, trash/, inbox/
```

`inbox/` holds a recording from the moment Record is pressed until its import succeeds
(then the copy inside the memory is the only one). A crash leaves the WAV there.

## Learning

`learned/categories.json`: one sparse centroid per category (hashed unigrams and bigrams),
seeded from the category description, updated on every `set_category`; moving a memory away
from a category the user had set takes that example back (`unlearn`). The clip's shape
(length, pace, speaker count) is kept apart from the words and adds at most a small bonus
once a category has examples, so one correction cannot claim every clip of the same shape.
Corrections are also logged in the index (`corrections` table).

## Not built yet (Phase 1 backlog)

Droplet sync (DRQ1 over nusb, simulator conformance), native audio playback, speaker
diarization and "You", embedding-based classifier, local LLM summaries, Notion/Google Docs
exporters, WASM plugins, MCP server, signing and updater, tray agent and autostart.
