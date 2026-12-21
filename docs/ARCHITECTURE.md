# Architecture (as built)

See docs/PHASE0.md for the reasoning. This file tracks what exists.

```
apps/desktop/src          React UI: views, tokens, strings; talks to the backend only through docs/UI-API.md
apps/desktop/src-tauri    Tauri 2 backend: commands, one worker thread, events
crates/lake-cli           `lake`: the same core from a terminal
crates/lake-ml            engines: sherpa-onnx (Parakeet/Whisper/Moonshine + Silero VAD), label router (candle), enricher, model manager
crates/lake-core          memory + transcript model, library, SQLite index, pipeline, markdown, export, hooks, edits
crates/lake-audio         decode (Symphonia, libopus), resample, peaks, normalise, microphone capture (cpal)
```

## Pipeline

`import_file` → `copy` (source into the memory dir) → `decode` (peaks, duration) → `transcribe`
(16 kHz mono, RMS-normalised, VAD regions, recogniser) → `route` (labels, see docs/ROUTER.md;
stays pending without its model and runs later, without holding the memory back) → `enrich` (title,
summary, actions; media parts left out) →
`write` (memory.md, index) → `export` (optional, never fatal) → `hooks` (on-memory). Stage
states live in `memory.json`; `process(dir)` runs whatever is not done.

## Library

```
<library>/lake.toml, lake.sqlite, memories/YYYY/MM/DD/<stamp>-<ulid>/, learned/, models/, hooks/<event>/, trash/, inbox/
```

`inbox/` holds a recording from the moment Record is pressed until its import succeeds
(then the copy inside the memory is the only one). A crash leaves the WAV there.

## Labels and learning

Four fixed labels (`lake-core/src/labels.rs`), at least one per memory: conversation, reminder
and research where they fit, memory for everything else (`Memory::settle_labels`). TV and film
are not a label: the router sets those parts aside (`media_parts`). The router (`lake-ml/src/router.rs`) embeds each sentence span with
multilingual-e5-base and scores them with logistic heads from `models/router/heads.json`; how
they were trained and how well they do is in docs/ROUTER.md. `memory.json` keeps every score
(`routing`, with the passage behind each label that is on), the user's `label_overrides` (they
always win) and `hook_labels`; `labels` is what the three settle to.

`learned/router.json`: one example per correction (the memory's text vector, the label, on or
off). A new clip within cosine 0.88 of an example is pulled towards it, more the closer it is,
so a correction moves similar memories and leaves the rest alone. Setting a label back to what
Lake had said removes the example. Corrections are also logged in the index (`corrections`).

## Not built yet (Phase 1 backlog)

Droplet sync (DRQ1 over nusb, simulator conformance), native audio playback, speaker
diarization and "You" (which would settle TV drama versus a real conversation), local LLM summaries, Notion/Google Docs
exporters, WASM plugins, MCP server, signing and updater, tray agent and autostart.
