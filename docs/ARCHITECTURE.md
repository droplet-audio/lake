# Architecture (as built)

This file tracks what exists.

```
apps/desktop/src          React UI: views, tokens, strings; talks to the backend only through docs/UI-API.md
apps/desktop/src-tauri    Tauri 2 backend: commands, one worker thread, events
crates/lake-cli           `lake`: the same core from a terminal
crates/lake-ml            engines: sherpa-onnx (Parakeet/Whisper/Moonshine + Silero VAD), label router (candle), enricher, model manager
crates/lake-core          memory + transcript model, library, SQLite index, event log, pipeline, markdown, export, hooks, edits
crates/lake-device        the Droplet over USB: clip sync, gesture map, device settings (nusb)
crates/lake-audio         decode (Symphonia, libopus), resample, peaks, normalise, microphone capture (cpal)
```

## Pipeline

`import_file` → `copy` (source into the memory dir) → `decode` (peaks, duration) → `transcribe`
(16 kHz mono, RMS-normalised, VAD regions, recogniser) → `route` (labels, see docs/ROUTER.md;
stays pending without its model and runs later, without holding the memory back) → `enrich` (title,
summary, actions; media parts left out) →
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
and `<library>/state.json`. A rule whose steps name results (`into`) runs through `run::advance`:
each step's state goes into `runs` and its result into `runs/<rule>/` in the memory's folder
(`rules/made.rs`) before the next step starts, which is what `resume` and `retry` go by. Contract: docs/RULES.md.

`lake-core/src/plugins.rs`: a plugin is `<library>/plugins/<folder>/plugin.toml` plus programs;
the ones inside Lake are manifests in `BUILT_IN` with their actions in `built_in`. `offered`
feeds the rule compiler, so a rule naming an action that is not loaded on this system is a
reported mistake. A program runs through the hook runner (`hooks::run_one`) and its answer is
merged by `hooks::apply`, which is what makes "add, never take away" hold. Every action reports
what it added (`memory::Added`, kept in `runs`), and `rules::undo` removes exactly that.
`needs.rs` lists what is open across the library. Contract: docs/PLUGINS.md.

`lake-core/src/connections/`: a connection to one outside service is a type behind the
`Connection` trait with a fixed declaration (hosts, what is sent). Its actions are offered to
rules like a plugin's; `run.rs` hands them to `connections::call`, the one door: it checks the
setup in `lake.toml` and the daily cap (counted from `connector.called` events), reads the key
from the system keychain (`keys.rs`), wraps the transport in `http::Guard`, which refuses any
host the declaration does not name, and logs the call. An action that takes fields
hands back a form (none ships now; the tests keep one); `fill.rs` has a model fill what the rule left open and checks
every value on the computer before the person sees it. Claude (`anthropic.rs`) and ChatGPT
(`openai.rs`) hold only their service's request and answer shapes; what a question is made
of and what is made of the answer is shared in `asker.rs`. The transport is `lake-ml::net`
(`reqwest`), plugged in by `lake` and the app at start; without it every request is refused.
A step that takes minutes (`anthropic.ask`, `openai.ask`) is marked `queued` first. `lake` runs it in
place; the app asks for it to be put off (`rules::queue`) and runs `rules::work` on a thread
with an index of its own. Contract: docs/CONNECTIONS.md.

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
