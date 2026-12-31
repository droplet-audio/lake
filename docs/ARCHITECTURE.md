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

A clip from a Droplet is made by a button press, and the Droplet stamps where in the clip the
press falls: what lies before it was kept from before the press, what follows was recorded on
purpose. The sync writes the stamp into the note beside the clip, the import copies it into
`memory.json` as `source.press_ms` (`lake-core/src/clip_note.rs`; a memory imported before Lake
kept it gets it from that note the next time it is worked on, `lake resume <id>`), and
`Memory::pressed_at` is where everything reads it: `memory.md` (`button_pressed` and a line in
the transcript) and the app (a flag on the waveform, a mark among the words, one line on what
was kept). A file, and a clip no press made, have none.

A memory's folder holds every file of its clip, so "Show files" in the app shows them all:
`source.flac` is the stereo FLAC the sync made (left is the top microphone) and
`original.drp` is the Droplet's own bytes, the Opus of both microphones exactly as the device
stored it (`clip_note::keep_original`). The import moves them there from the sync's `raw/`
folder, so they are stored once: only if they are the bytes the clip's note names
(`raw_sha256`), written like the sync's copy (`library::write_durable`: flushed and read back)
and never over a file that is there, and the file under `raw/` is removed after that. The
note's `raw` keeps the name the bytes had, which carries the Droplet's own guess of the time.
An import that was stopped before the move finishes it when the memory is next worked on.
Bytes named the way they were before clips were told apart by their stamp
(`<start second>_<number>.drp`) stay under `raw/`, because a line of `synced.txt` from then
counts only with them (`clip_note::ledger_needs`); the sync has not named any that way since.
A memory imported before Lake did this keeps its bytes under `raw/` until it is worked on
again (`lake resume <id>`); Lake does not go through the library to move them. A hook may read
`original.drp` and cannot change it in a protected library, as with the recording.

## Events

`lake-core/src/events.rs`: an append-only `events` table in `lake.sqlite`. The pipeline
(`pipeline.rs`) emits what Lake did, `edit.rs` what the person changed, the desktop backend
what the Droplet did; `lake events` prints the log. A person's change to a memory goes through
`edit.rs` and nowhere else, so every one is an event. Kinds and fields: docs/EVENTS.md.

## Search

`lake-core/src/search.rs`: every transcript is cut into passages of 60 words, a new one every
30, kept in `lake.sqlite` (`passages` with the time of each word and where speakers change,
`passage_fts` with the text, stemmed). A memory's title and tags are one more passage, and a
word of the title counts for every passage of its memory. A search scores each passage by the
share of the query's words it holds, rare words weighing more, squared, with the keyword rank
(BM25) ordering passages that hold the same words. A typed word no passage holds (a typo, a
name the recogniser spelled its own way) stands for the words ever said (`passage_words`) that
are one letter away from it, two for words of seven letters or more, and the passages holding
those count for 0.8 of its weight. When there is no such word it is looked up by its letter
triples in `passage_tri`: the 50 passages sharing the most of them count as holding it, the
first for 0.8 of its weight, the last for nearly none. Either way the word or pair of words
most like it is marked in the quote and listed in `near`.

Meaning: where the label router's model (multilingual-e5-base) is installed, every passage also
gets a vector from it (`engines::Embedder`, implemented by `lake-ml`'s `E5Router` with the
model's "passage: " and "query: " prefixes), kept as one signed byte per value in
`passage_vectors` beside a hash of the passage's text. `pipeline::process` makes a memory's
vectors when it is done, the app's worker and `lake reindex` make the ones that are missing
(about 30 s per hour of speech on four cores), and `lake reindex` keeps a vector whose passage
still says the same, since only the model can make it again. A search with an embedder compares
the query's vector with all of them: the 200 closest passages become candidates, and closeness
(1 for the closest, 0 for the 200th) takes the keyword rank's place in the score. A passage with
none of the query's words is `by_meaning`; its quote is the half of the passage that its closer
neighbour shares. Without the model, or for passages without a vector, search works by words.
The app's `search` uses the model while it is in memory and loads it in the background when it
is not, so the first search after a pause answers by words. The answer is one entry per memory: its best
passage as a moment (a quote of at most 30 words around the matches, its start and end in the
recording, who said it), then up to three other moments. `Index::upsert` writes a memory's
passages, `lake reindex` rebuilds them, and `pipeline::backfill_passages` reads the memories an
older Lake indexed (at the app's start and before `lake search`).

In the app a result is a card per memory (`components/Moments.tsx`): the quote, who said it, when, and
why it is there when it lacks a typed word. `Index::search_with` orders results by that reason
(each moment's `fit`: `words` when every typed word is there, `near` when every word is there once
near spellings count, `some` when a word is missing, `meaning` when none is there) and by score
within each, so `lake search` prints the order the app shows, as one list without headings. One near spelling beside a missing word is `some`: listing it above results that hold the other
words as typed cost up to seven points of recall on the benchmark. Opening one hands the moment to the
detail view, which moves the player to `start_ms`, marks the sentences it covers and puts a tick on
the waveform for each moment of that memory.

The app searches as the person types: 200 ms after the last key, answers to older queries dropped,
the last results left standing meanwhile. The Tauri `search` command runs off the main thread, makes
the query's vector before it locks the index, and never waits for the model: while it is loading (it
is asked for when the search field is entered) a search answers by words.

A search can be kept to a period (`search::Period`, `Index::search_in`): the memories recorded in
it are found first (`memories.whenat`), and words, near spellings and the closest passages by
meaning are all taken among those, so the period never empties a list that has results in it.

`lake-core/src/searches.rs`: the app keeps what was searched and which results were opened in
`<library>/searches.jsonl`, one JSON object per search (`at`, `lake`, `query`, `shown`, `opened`, and
`by_words` when the meaning model was not in memory, `since` when it was kept to a period), so search can be judged by real use. `shown`
and each `rank` follow the order of the screen, top to bottom, which is the order `lake search` prints. A result counts as opened when it stood for two seconds or was
played. The format only grows. It is the person's file, not an index: `lake reindex` leaves it alone.
Only the app writes it, `[search] remember = false` stops that, `lake searches clear` empties it, and
a deleted memory is taken out of it. It belongs to no memory, so exports, hooks, rules and plugins never get it.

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
<library>/lake.toml, lake.sqlite, state.json, searches.jsonl, memories/YYYY/MM/DD/<stamp>-<ulid>/, learned/, models/, hooks/<event>/, rules/*.toml, rules/lists/*.txt, plugins/<folder>/plugin.toml, notes/<note>.md, scripts/, trash/, inbox/
```

`lake.toml` names the format the library is written in (`[library] format`: 1 for a plain
library, `library::FORMAT_PLAIN`, and 2 for a protected one, `library::FORMAT`, the newest
this Lake reads). `Library::open_or_create` reads it before it makes or writes anything and
refuses a higher one with `library::NewerLibrary`, whose words say to update Lake: `lake`
prints them and the app shows them in a message box and quits. A library a newer Lake wrote is
therefore never read wrongly or written into by an older one. A library that says 2 and has
lost its `vault.json` is refused the same way (`library::MissingVault`).

`trash/` holds deleted memories (`lake-core/src/trash.rs`). `edit::delete` moves a memory's
folder there, writes `deleted.json` (`{"at": …}`) into it, and removes the other copies Lake
made of the recording: the player's WAV in the app's cache, and for a clip synced from a
Droplet its FLAC, note and what is left under `raw/` in `droplet/<serial>/`, when the memory was imported
from that FLAC and no other memory was. `synced.txt` keeps the clip's line, so a Droplet that
still holds the clip does not hand it over again. A clip synced before notes were written
loses its FLAC only, and only when its bytes are the memory's. What the notes export wrote into
a folder of the person's is not touched. `trash::sweep` removes a folder for good 30 days
after its `deleted.json` says (`KEEP_DAYS`); it runs when the app starts, when the app's
Settings are opened, on `lake trash` and after every delete. A folder with no `deleted.json`
gets one when it is first seen, so nothing deleted before this existed goes early.
`trash::empty` removes everything at once (Settings > Maintenance, `lake trash empty`). Until
then a memory comes back by moving its folder under `memories/` and running `lake reindex`;
a Droplet clip's copies under `droplet/` do not come back with it, but its folder has the
recording and the Droplet's own bytes (`original.drp`).

`inbox/` holds a recording from the moment Record is pressed until its import succeeds
(then the copy inside the memory is the only one). A crash leaves the WAV there. In a
protected library the take is a locked file as it is written, and the app brings in what a
crash left the next time it opens the library (docs/VAULT.md).

The library folder belongs to one account: on macOS and Linux `Library::open_or_create` makes
it with rights for its owner only (`0700`) and takes the group's and everyone else's rights
away from one that is already there (`library::create_private`), each time it is opened. The
rights of what is inside are left as they are, since nobody else can get that far, and a hook
stays runnable. The app keeps its playback copies in a folder closed the same way. On Windows
the folder keeps the rights of the place it is in; a home folder there is its account's alone.

`lake-core/src/vault/`: the key a library can be locked with, its 24 recovery words, a
passphrase that opens it (`vault.json`), and locking and opening a file as an age file. A
library with a `vault.json` is a protected one: `library::read`, `open`, `write_atomic`,
`append`, `copy`, `decode` and `sha256_file` are the door every file of a memory goes through,
and for such a library they lock on the way in and unlock on the way out (`vault::open` keeps
which libraries are unlocked). For any other library they are the plain file calls they were.
Its index is a SQLCipher file locked with a key made from the library's
(`Index::open`, `index::lock_file`); SQLCipher is the SQLite every library's index is read
with, and without a key it reads and writes plain SQLite files. `vault::switch`
turns a library into a protected one and back, file by file, each copy read back and
compared before it takes the original's place: `lake protect` and `lake unprotect`. Every
other `lake` command asks for the passphrase of a protected library first. A hook, a
plugin's program or a script runs there on a plain copy of the memory's folder that Lake
lays out outside the library and takes the changes back from (`working.rs`). The app turns protection on from a box in
Settings, after starting again so that nothing has the library open (`begin_protecting`,
`protect_library`). It asks for a protected library's passphrase before it reads anything
(`library_lock`, `unlock_library`: its state, worker and watchers start once it is unlocked),
or on a Mac for a fingerprint, when the person turned that on (`vault::kept`, `presence.rs`), plays its recordings from memory through a protocol of its own (no plain
copy on the disk: docs/UI-API.md), and records there into a take that is locked as the
sound comes in (`library::start_take`, `library::finish_take`). A Droplet
sync writes its copies through the same door (`library::write_durable`: flushed, then read
back through the key), so they are locked files there. Format and what is still missing:
docs/VAULT.md.

## Labels and learning

Three fixed labels (`lake-core/src/labels.rs`), at least one per memory: conversation and
reminder where they fit, memory for everything else (`Memory::settle_labels`). TV and film
are not a label: the router sets those parts aside (`media_parts`). The router (`lake-ml/src/router.rs`) embeds each sentence span with
multilingual-e5-base and scores them with logistic heads from `models/router/heads.json`; how
they were trained and how well they do is in docs/ROUTER.md. `memory.json` keeps every score
(`routing`, with the passage behind each label that is on), the user's `label_overrides` (they
always win) and `hook_labels`; `labels` is what the three settle to.

Beside the three there are labels the router does not sort into: the person's own
(`[[labels]]` in `lake.toml`, `labels::add`, `lake labels`).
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

A title is the clip's first sentence that says something (`lake-ml/src/enrich.rs`), unless the
library has a title model: a folder in its `models` directory, named by `[models] titler` in
`lake.toml` (default `flan-t5-title`), holding a fine-tuned flan-t5 as `model.gguf` (the weights,
quantized or not), `config.json` and `tokenizer.json` (as transformers saved them). The name is a
folder name, never a path.

`models/manifest.toml` has a download for the default name: TinySummary 1.0 (0.7B), a flan-t5-large
fine-tuned to write a few words on what was said around the button press, 494 MB, published at
`github.com/droplet-audio/tinysummary`. `lake models pull flan-t5-title` or its Download button in
Settings fetches it; Lake does not fetch it on its own. A folder with another name, or one put under
the default name by hand, is used the same way; a download replaces what is under the default name.

With the folder there, `lake-ml/src/title.rs` asks the model for clips in English with at least
40 of the wearer's own words. Where the recogniser names no language the words decide: under a
third of them in `ordinary_words.txt` (11,000 words that real captions write in lower case)
means the clip is not English and keeps its first sentence. The model titles 170 of the words, and
its title is taken as written. Which 170 goes by the button press that made the clip
(`EnrichInput::press_ms`, from `Memory::pressed_at`), because what the person kept the clip for
was said around the press, wherever the clip begins:

| The clip | The model reads |
|---|---|
| a look-back save: nothing was said after the press | the last 170 words |
| a recording that went on after the press | 60 words from before the press and 110 after it |
| no press: an imported file, the next part of a long clip | the first 170 words |

A look-back save of 30 s is about 80 words, so all of it is read either way; the choice matters
for a longer look-back, whose opening may be minutes from the press.

A model reads well only what it was taught on, so how the words are handed over is the model's
own: `input.json` in its folder (`title::Reading`). Every field may be left out:

| Field | Default | Meaning |
|---|---|---|
| `prefix` | `"Title this transcript: "` | what stands before the passage |
| `tidy` | `true` | sentences that are only "Yeah." or "Mm-hmm." and hesitations are taken out first |
| `voice` | `"none"` | how a change of voice is marked: `"letter"` ("A: " before each turn, lettered as the voices come up in what is read), `"arrow"` (">> "), `"sentinel"` ("<extra_id_0> ") or `"none"` |
| `press` | `null` | what stands where the button was pressed, such as `"^"`; a voice is named again after it |
| `sep` | `" "` | what joins the voice turns and the press mark |
| `window`, `before` | `170`, `60` | how many words are read, and how many of them from before the press in a clip that went on |
| `banned` | `[]` | what the model may never write into a title, such as its own marks `"A:"` and `"^"`: a candidate title is not grown with the token that would complete one |

A folder without the file is read the default way, as the first title models were taught: tidied
words, no marks. A file with a field Lake does not know, or values it cannot follow, means Lake
cannot hand a clip over as the model expects: the folder is not used and titles stay first
sentences. The voices are the speaker stage's (`speaker_id`); which of them is the wearer is not
marked. A model writes none of the marks its `banned` list names; a list entry the tokenizer
makes nothing of is refused like an unknown field. No title keeps the first sentence. A check
that refused a title holding a word nobody said, or one word twice, was measured on real speech
and left out: of 140 titles a fine-tuned flan-t5-large wrote it refused twelve, eight of them
good and one bad.

`provenance.enricher` says which wrote the title: `heuristic-v2`, or `heuristic-v2+<folder>`.
Memories made before the folder was there keep their titles; a title typed by hand is never
replaced.

`lake-ml/src/title_t5.rs` runs the model on the CPU with candle. The model reads its prefix
and the passage, 400 tokens at most, and writes at most 20 tokens, the best of four
candidates grown side by side (beam search as transformers' `generate` runs it). candle 0.11.1 computes T5's position buckets wrongly in its quantized model,
so `vendor/t5-quantized` carries that one file corrected (its README says what differs). A T5 that
scales its output (the first T5, not flan-t5) is refused: candle scales it the wrong way.

The decoder keeps its work between tokens: the keys and values of the passage are computed once a
title, those of the title so far follow each candidate as the search drops and splits them, and
each step reads only the newest token. Nothing is kept from one title to the next.

A test holds Lake to PyTorch: `crates/lake-ml/tests/fixtures/tiny-t5` is a T5 of two layers
with random weights, and Lake must write what PyTorch wrote for six passages.

The weights stay in memory once loaded (about the size of the file). On four cloud CPU cores an
8-bit flan-t5-base (263 MB) takes about 1.5 s a title and an 8-bit flan-t5-large (832 MB) about
3 s; neither is measured on a Mac.
