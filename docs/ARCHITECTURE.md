# Architecture (as built)

This file tracks what exists.

```
apps/desktop/src          React UI: views, tokens, strings; talks to the backend only through docs/UI-API.md
apps/desktop/src-tauri    Tauri 2 backend: commands, one worker thread, events
crates/lake-cli           `lake`: the same core from a terminal
crates/lake-ml            engines: sherpa-onnx (Parakeet/Whisper/Moonshine + Silero VAD), label router (candle), enricher, title model (titler, pure Rust), model manager
crates/lake-core          memory + transcript model, library, SQLite index, event log, pipeline, markdown, export, hooks, edits
crates/lake-device        the Droplet over USB: clip sync, gesture map, device settings (nusb)
crates/lake-audio         decode (Symphonia, libopus), resample, peaks, normalise, microphone capture (cpal)
```

## Pipeline

`import_file` → `copy` (source into the memory dir) → `decode` (peaks, duration) → `transcribe`
(16 kHz mono, RMS-normalised, VAD regions, recogniser) → `route` (labels, see docs/ROUTER.md;
stays pending without its model and runs later, without holding the memory back) → `enrich` (title,
summary, actions; media parts left out; see Titles below) →
`write` (memory.md, index) → `export` (optional, never fatal; an `on-export` hook can hold it
back) → `hooks` (on-memory, see docs/HOOKS.md; the other hook events run where they happen,
and a resume tries the failed ones again here). Stage
states live in `memory.json`; `process(dir)` runs whatever is not done.

## Events

`lake-core/src/events.rs`: an append-only `events` table in `lake.sqlite`. The pipeline
(`pipeline.rs`) emits what Lake did, `edit.rs` what the person changed, the desktop backend
what the Droplet did; `lake events` prints the log. A person's change to a memory goes through
`edit.rs` and nowhere else, so every one is an event. Kinds and fields: docs/EVENTS.md.

## Rules

`lake-core/src/rules/`: `compile.rs` turns `<library>/rules/*.toml` into a `RuleSet` (every
phrase of every rule in one Aho-Corasick automaton, every regular expression behind a second
one over the literals it needs, rules indexed by event); `eval.rs` judges an event's facts
against it, scanning each text once; `run.rs` takes events off the log as the consumer `rules`
(`Index::claim`, so each is handled once), applies what the rules ask through `refresh_outputs`,
and logs `action.ran` and the events that follow. `rules::settle` is called where a unit of work
ends: `pipeline::process`, each edit in `edit.rs`, the app's device events and its start. What a
rule did to a memory is in that memory's `runs`; state rules keep is in `memory.json` (`state`)
and `<library>/state.json`. Contract: docs/RULES.md.

`lake-core/src/plugins.rs`: a plugin is `<library>/plugins/<folder>/plugin.toml` plus programs;
the ones inside Lake are manifests in `BUILT_IN` with their actions in `built_in`. `offered`
feeds the rule compiler, so a rule naming an action that is not loaded on this system is a
reported mistake. A program runs through the hook runner (`hooks::run_one`) and its answer is
merged by `hooks::apply`, which is what makes "add, never take away" hold. Every action reports
what it added (`memory::Added`, kept in `runs`), and `rules::undo` removes exactly that.
`needs.rs` lists what is open across the library. Contract: docs/PLUGINS.md.

## Library

```
<library>/lake.toml, lake.sqlite, state.json, memories/YYYY/MM/DD/<stamp>-<ulid>/, learned/, models/, hooks/<event>/, rules/*.toml, rules/lists/*.txt, plugins/<folder>/plugin.toml, notes/<note>.md, scripts/, trash/, inbox/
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

Beside the four there are labels the router does not sort into: `notes-to-self`, which ships
with Lake, and the person's own (`[[labels]]` in `lake.toml`, `labels::add`, `lake labels`).
A rule's `label.add` or the person puts them on a memory, and they sit beside whatever the
router decided. Removing one from the list does not rewrite memories that carry it.

`learned/router.json`: one example per correction (the memory's text vector, the label, on or
off). A new clip within cosine 0.88 of an example is pulled towards it, more the closer it is,
so a correction moves similar memories and leaves the rest alone. Setting a label back to what
Lake had said removes the example. Corrections are also logged in the index (`corrections`).

## Not built yet

Native audio playback, local LLM summaries, Notion/Google Docs exporters, WASM plugins, an MCP
server, a tray agent, firmware updates from the Droplet tab.

## Titles

A title is the clip's first sentence that says something (`lake-ml/src/enrich.rs`). When the
title model is downloaded (`[models] titler` in `lake.toml`, default `lake-titler-v2`: 5.8 million
parameters, one 6.5 MB file, the published titler v2 tuned by us on human titles of real speech, English only, run on the CPU by the pure-Rust `titler` crate, vendored in `vendor/titler`),
`lake-ml/src/title.rs` asks it instead, for clips in English with at least 40 of the wearer's
own words. Where the recogniser names no language the words decide: under a third of them in
`ordinary_words.txt` means the clip is not English and keeps its first sentence.

1. The words are tidied (sentences that are only "Yeah." or "Mm-hmm." and hesitations go) and
   the model titles the first 170 of them.
2. The title is refused if it holds a name or a number that was never said in the clip, a filler
   word, or one word twice. A word nobody said passes only when it is an ordinary English word
   (`ordinary_words.txt`, 11,000 words that real captions write in lower case; names are not in it).
3. After a refusal the model titles up to four 110-word passages spread over the clip, and the
   first title that passes is taken. If none passes, the first sentence stays.

`provenance.enricher` says which wrote the title: `heuristic-v2`, or `heuristic-v2+lake-titler-v2`.
Memories made before the model was downloaded keep their titles; a title typed by hand is never
replaced. About 0.3 s a title on one core.

### A flan-t5 in a folder

`[models] titler` can also name a folder in the library's `models` directory that the manifest
does not know, holding a fine-tuned flan-t5: `model.gguf` (the weights, quantized or not),
`config.json` and `tokenizer.json` (as transformers saved them). Lake has no download for such a
model and none is published; the folder is put there by hand. `lake-ml/src/title_t5.rs` runs it
on the CPU with candle. The name is a folder name, never a path, and `provenance.enricher`
carries it (`heuristic-v2+<folder>`).

The same clips get a model title (English, at least 40 of the wearer's words) and the words are
tidied the same way, but the model titles only the first 170 words and its title is taken as
written: step 2 was made for the tiny model, and of 140 titles a fine-tuned flan-t5-large wrote
for real speech it refused twelve, eight of them good and one bad. No title at all keeps the
first sentence.

The model reads "Title this transcript: " and the passage, 400 tokens at most, and writes at
most 20 tokens, the best of four candidates grown side by side (beam search as transformers'
`generate` runs it). candle 0.11.1 computes T5's position buckets wrongly in its quantized model,
so `vendor/t5-quantized` carries that one file corrected (its README says what differs). A T5 that
scales its output (the first T5, not flan-t5) is refused: candle scales it the wrong way.

A test holds Lake to PyTorch: `crates/lake-ml/tests/fixtures/tiny-t5` is a T5 of two layers
with random weights, and Lake must write what PyTorch wrote for six passages.

The weights stay in memory once loaded (about the size of the file). On four cloud CPU cores an
8-bit flan-t5-base (263 MB) takes about 4 s a title and an 8-bit flan-t5-large (832 MB) about
11 s; neither is measured on a Mac.
