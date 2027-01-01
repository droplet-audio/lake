# Desktop UI ↔ core contract

The React UI talks to the Rust backend only through these Tauri commands and
events (`apps/desktop/src-tauri/src/lib.rs`). In a plain browser (`pnpm dev`
without Tauri) the UI runs against a mock that implements the same contract.

## Commands (`invoke`)

| Command | Arguments | Returns |
|---|---|---|
| `library_lock` | – | `{ path, protected, locked, unfinished, setting_up, turning_off, can_protect, touch_id, touch_id_why }`. The window asks this before anything else. `unfinished`: protecting this library was started and cut off, in the app or by `lake protect`, so some files are locked and some are plain; the window says so on the screen that asks for the passphrase, and `unlock_library` or `unlock_with_touch_id` finishes it. `setting_up`: a plain library that was asked to be protected just before this start (`begin_protecting`), so the window shows only the screens that do it and nothing else works until `protect_library` or `cancel_protecting`. `turning_off`: `null`, or for a protected library that is to be made plain again `asked` (in Settings just before this start, `begin_unprotecting`) or `unfinished` (the unlocking was started and cut off, in the app or by `lake unprotect`): the window shows only the screen that asks for the passphrase for that, and nothing else works until `unprotect_library`, `unprotect_with_touch_id` or, for `asked` only, `cancel_unprotecting`. `can_protect`: a plain library that this build can protect. `touch_id`: `unavailable` (a plain library, or no fingerprint check Lake can use: today anything but a Mac with Touch ID), `off`, or `on` (this computer's key store holds the library's key and `unlock_with_touch_id` opens it). `touch_id_why`: for a protected library on a Mac whose Touch ID cannot be used now, macOS's reason as a sentence (Settings shows the box switched off with it), otherwise `null`. While `touch_id` is `off` the window offers it once by itself (`lib/touchIdOffer.ts`, remembered in the window's own storage by library folder): after `protect_library`, or after `unlock_library` opened the library; a yes is `set_touch_id`. `protected`: the library's files are locked with a key (docs/VAULT.md). `locked`: Lake has not been given that key yet, the window shows only the screen that asks for it, and every command that reads or writes the library fails until `unlock_library` succeeds. A plain library is never `locked`. CLI twin: every `lake` command asks for the passphrase of a protected library |
| `unlock_library` | `{ secret }` | – ; `secret` is the passphrase or the 24 recovery words. Starts everything a plain library has from launch (the index, the import worker, the Droplet watcher, rules). Rejected with a sentence when `secret` does not open the library; checking takes about a second by design. Nothing keeps `secret`. In a library that is `unfinished` it first locks the files that are still plain (`lake://protecting`), as `lake protect` does; stopped by an error, it can be asked again and goes on where it stopped |
| `unlock_with_touch_id` | – | – ; asks for the fingerprint (the system's own prompt), then takes the library's key from the key store and starts the library as `unlock_library` does. Rejected with a sentence when the fingerprint is not given or no key is kept. No CLI twin: `lake` asks for the passphrase |
| `set_touch_id` | `{ on }` | `touch_id` as it stands after. `on`: asks for a fingerprint, then keeps the open library's key in the key store (the Keychain). Off: removes it, without asking |
| `begin_protecting` | – | – ; Settings > Library. Lake starts again, and the new start has `setting_up`: nothing has the library open while its files change. Rejected with a sentence while a recording runs or imports are queued, for a protected library, and in a build that cannot protect. CLI twin: `lake protect` |
| `prepare_protecting` | `{ passphrase }` | `{ words, ask }`: the 24 recovery words of the key just made, and which of them are asked back (counted from 0). Rejected for a passphrase under 8 characters. Nothing is written; asked again, it makes another key. Takes about a second |
| `protect_library` | `{ words }` | `{ files, bytes, left }`; `words` are the words asked back, in order. Locks every file (`lake://protecting`), then starts the library as `unlock_library` does. Wrong words are rejected with a sentence and change nothing |
| `cancel_protecting` | – | – ; before anything was locked: the library starts as the plain one it is |
| `begin_unprotecting` | – | – ; Settings > Library, the switch turned off. Lake starts again, and the new start has `turning_off: "asked"`: nothing has the library open while its files change. Rejected with a sentence while a recording runs or imports are queued, and for a plain library. CLI twin: `lake unprotect` |
| `unprotect_library` | `{ secret }` | `{ files, bytes, left }`; `secret` is the passphrase or the 24 recovery words. Unlocks every file (`lake://unprotecting`), removes the key a fingerprint opened from the key store, then starts the library as the plain one it is. What does not open the library is rejected with a sentence and changes nothing. Stopped by an error it can be asked again and goes on where it stopped; until it is finished every start has `turning_off: "unfinished"` |
| `unprotect_with_touch_id` | – | as `unprotect_library`, after a fingerprint, while `touch_id` is `on` |
| `change_passphrase` | `{ current, passphrase }` | –. `passphrase` opens the open protected library from now on, in place of the one before; only `vault.json` is written, and the 24 recovery words stay the same. `current` is the passphrase the library has or its 24 recovery words; `null` asks for a fingerprint instead, while `touch_id` is `on`. Rejected with a sentence, and nothing changed, when `current` does not open the library or `passphrase` has fewer than 8 characters. CLI twin: `lake passphrase` |
| `recovery_words` | `{ secret }` | the 24 recovery words of the open protected library, in order. `secret` as `current` of `change_passphrase`. CLI twin: `lake passphrase --words` |
| `cancel_unprotecting` | – | – ; before anything was unlocked: the library stays protected and `locked`. Rejected once the unlocking has started |
| `library_info` | – | `{ path, count, labels: [{id, name, description, count, color, own}] (`color` 0 for Lake's three, 1 to 6 for the others; `own` for those the person made), config: Config, status: Status, version }` |
| `list_memories` | `{ limit?: number }` | `MemorySummary[]` newest first |
| `get_memory` | `{ id }` | `{ memory: Memory, transcript: Transcript \| null, peaks: Peaks \| null, audio_path: string \| null, note: string, dir: string }`. In a protected library `audio_path` is `memory:<id>`, not a file (see Audio playback) |
| `playback_audio` | `{ id }` | `string \| null`: the file the player plays for this memory. Its own audio when that is WAV; otherwise a 16-bit WAV copy (same rate and channels) in Lake's cache folder (`<app cache>/playback/<id>.wav`), made on first use, which can take seconds for a long recording. The folder is kept under 1 GB, oldest copies first, and only this account can open it. `null` when the memory has no audio. In a protected library no copy is made: the answer is `memory:<id>` (see Audio playback) |
| `import_paths` | `{ paths: string[] }` | number of audio files found (folders are expanded); files already waiting are not queued twice but still count, so 0 means "no audio files here". A file whose audio is already in the library (same bytes, any name) makes no second memory: `lake://import-duplicate` names the one that exists |
| `prime_recording` | – | – (looks the microphone up ahead of a click; silent, nothing opens) |
| `start_recording` | – | `RecordingStatus` `starting` at once; `lake://recording` says when audio flows (into `<library>/inbox`, as a locked file in a protected library) |
| `stop_recording` | – | `{ duration_ms, imported }`; the take is queued like an import, or dropped when under 500 ms; during `starting` it cancels; when nothing is recording it returns `{ duration_ms: 0, imported: false }` (a second click is not an error) |
| `recording_state` | – | `RecordingStatus` |
| `resume_memory` | `{ id }` | – |
| `search` | `{ query, since? }` | `[{ id, snippet, rank, start_ms, end_ms, speaker, score, all_words, in_title, by_meaning, near, fit, more }]`: the memories that fit best, each with its best moment, in the order they are listed: by `fit` (`"words"`: every typed word is there; `"near"`: every word is there once near spellings count; `"some"`: a word is missing; `"meaning"`: none is there), by `score` within each. `snippet` is what was said there (matches in `[` `]`, `…` where it is cut), `start_ms` and `end_ms` where it is in the recording (both 0 when `in_title`: the match is the title), `speaker` who said the first matched word or `null`, `score` 0..1 (`rank` is its negative), `all_words` whether every word of the query is in that passage or the title. `by_meaning` says that no word of the query is in the quote: the passage is close to it in meaning, which Lake can tell while the sorting model is in memory (a search made while it is not answers by words and starts loading it, 1 to 2 s). `near` lists the words of the quote that stand for a typed word nobody said as typed (the nearest spelling, "least" for "lease"; they are marked in `snippet` too, and such a moment never has `all_words`). `more` lists up to three other moments of the same memory, each `{ start_ms, end_ms, snippet, speaker, score, all_words, in_title, by_meaning, near, fit }`. Not every word has to be there, and a word matches its other forms ("promised", "promise"). `since` (RFC 3339) keeps the search to memories recorded from that moment on: the app's "Past week", "Past month" and "Past year" send the start of the day 7, 30 or 365 days ago |
| `note_search` | `{ at, query, shown, opened, since? }` | `bool`. Keeps a search on this computer, in `<library>/searches.jsonl`. `at` is when the results stood (RFC 3339, UTC); a call with the same `at` and `query` as the last one replaces its line, so a search stays one line as results are opened. `shown` is the first ten results in the order of the screen `[{ id, start_ms, end_ms, in_title? }]`, `opened` the results the person stayed on for two seconds or played, in the order it happened `[{ at, id, start_ms, end_ms, rank, moment, played }]` (`rank` is the place on the screen from 0, `moment` 0 for the result's best moment and 1.. for one of its others, `played` whether audio played while it was open), empty for a search left without opening anything. Lake adds its version (`lake`) and `by_words` when that search was answered without the meaning model; `since` is kept when the search was held to a period. `false` when `search.remember` is off in the config: nothing was kept |
| `trash_count` | none | `number`: how many deleted memories are in `<library>/trash/`, after those deleted 30 days ago or more have been removed for good |
| `empty_trash` | none | `number`: removes everything in the trash for good, returns how many memories went |
| `searches_kept` | none | `number`: how many searches are kept |
| `clear_searches` | none | `number`: forgets every kept search, returns how many there were |
| `set_label` | `{ id, label, on: boolean \| null }` | `Memory`; `null` hands the label back to Lake (Lake learns from corrections) |
| `warm_router` | – | – (a memory is open: loads the sorting model in the background if it was let go after 10 min idle) |
| `set_title` | `{ id, title }` | `Memory` |
| `set_done` | `{ id, todo, done: boolean }` | `Memory`; ticks one of its to-dos (`actions`, and the `needs` rules put there) off or unticks it. `todo` is the to-do's text. Saved in `memory.json` as `done`, so it holds across restarts and computers |
| `list_rules` | none | `RuleListing`: `{ folder, rules: RuleView[], problems }`. Every rule that loaded, in the order they are tried, with its condition on one line, its actions, and how many memories it acted on in the last seven days. `simple` is the rule as the form holds it (`null` when it is not plain enough) and `editable` says it lives in `rules/app.toml` |
| `try_rule` | `{ id, rule }` | `TriedRule` (`holds`, `steps`: `action`, `ok`, `note`, `into`, `made`, `reused`, `values`): one rule tried on a memory on paper. Nothing is sent, asked or written; a step that would call a service shows the result of its last real run on that memory (`reused` is when), or a stand-in. |
| `list_prompts` | none | `SavedPrompt[]` (`name`, `text`): the prompts kept in `<library>/prompts/`, by name. |
| `save_prompt` | `{ name, text }` | `SavedPrompt[]`; keeps the text under the name, in place of the one that had it. |
| `remove_prompt` | `{ name }` | `SavedPrompt[]` |
| `save_rule` | `{ rule: SimpleRule }` | `RuleListing`; writes a rule made in the form to `rules/app.toml` (an empty `id` makes a new one). A step holds its `action`, its text `args`, its yes-or-no `flags` (`ask_first`, `search`) and, for a step that fills fields, `fields` by the service's id (`{ name, always }` or `{ name, empty: true }`; one not named is left to Claude). The form lists what a step can pick from with `connection_choices` (`database`, `fields:<database>`). Refused with the reason when it would not compile or the rule lives in another file. `SimpleRule` is `{ id, title, groups: [[{ field, op, values }]], then: [{ action, args }] }`: every test of a group must hold and one group is enough |
| `delete_rule` | `{ rule }` | `RuleListing`; deletes a rule that is in `rules/app.toml` |
| `add_label` | `{ name, color?: 1..6 }` | `LabelInfo`; a label of the person's own, kept in `lake.toml` |
| `remove_label` | `{ id }` | nothing; takes one of the person's own labels off the list (memories keep it) |
| `set_rule_on` | `{ rule, on: boolean }` | `RuleListing`; switches a rule on or off (kept in `lake.toml`, the rule file is not touched) |
| `rule_activity` | `{ id: string \| null, limit }` | `RuleActivity[]`, newest first: each time a rule acted on that memory, or on any (`null`), with what it did and whether it can still be taken back |
| `undo_rule` | `{ id, rule }` | `Memory`; takes back what the rule added to the memory. Emits `lake://memory-updated` |
| `step_values` | `{ id, rule }` | `StepValue[]` (`name`, `value`, `source`, `by`, `note`, and `key` when the action calls the value something else): the exact values the rule's step that waits for a yes in this memory would send. A memory's `needs` entry for such a step carries `ask` (`kind`: `approve`, `failed`, `unknown`, `edited`, `setup` or `cap`; `rule`; `step`; `reach`: `own` or `others`; `connection`: for `setup` and `cap`, the connection the step needs) |
| `set_step_value` | `{ id, rule, name, value }` | `StepValue[]`; changes one of those values before the yes and marks it `by: "you"` |
| `answer_step` | `{ id, rule, answer, step?, stop_asking? }` | `Memory`. `answer` is `send` (the waiting step sends the values on file and the rule goes on; `stop_asking` makes this step not ask again), `dont_send` (the rule ends there), `retry` (run again from `step`, or from where it stopped) or `done` (a step that may have run when Lake stopped did). Emits `lake://memory-updated`. CLI twins: `lake rules approve`, `reject`, `retry`, `done` |
| `list_connections` | none | `ConnectionStatus[]`: each connection's declaration (`id`, `name`, `about`, `hosts`, `sends`, `never`, `costs`, `keeps`, `caps`), `on`, `has_key` (`null`: the keychain cannot be asked), `settings`, its `setup` screens, its `actions` and `used` (each cap with today's count). CLI twin: `lake connect` |
| `test_connection` | `{ id, key: string \| null }` | what was checked, in words; tries the pasted key, or the kept one for `null`, and keeps nothing. CLI twin: `lake connect test` |
| `connection_choices` | `{ id, step, key: string \| null }` | `{ value, label }[]` for a `choose` screen |
| `connect` | `{ id, key: string \| null, settings, caps }` | what was checked. The key goes to the system keychain only if the service takes it; `null` keeps the one there. CLI twins: `lake connect <id>`, `lake connect cap` |
| `disconnect` | `{ id, forget }` | – ; off, and with `forget` the key is deleted. CLI twins: `lake connect off`, `lake connect forget` |
| `open_key_page` | `{ id }` | – ; opens the service's own key page in the browser |
| `list_plugins` | none | `PluginList`: `{ folder, scripts_folder, scripts, plugins }`, the scripts a rule can run and the plugins inside Lake and in the library, each with its actions and, when it is not loaded, why |
| `delete_memory` | `{ id }` | – |
| `models_status` | – | `[{ spec: ModelSpec, installed, path }]` |
| `pull_model` | `{ id }` | – (progress by events) |
| `get_config` / `set_config` | – / `{ config }` | `Config` |
| `export_all` | – | notes written |
| `reindex` | – | memories indexed |
| `reveal` | `{ path }` | opens the folder in the file manager (for a file, the folder it is in). Only a folder inside the library or inside the notes export folder (`export.path`); any other path is an error |
| `update_info` | – | `UpdateInfo` |
| `update_check` | – | Check now: asks the feed and stops there. `UpdateInfo` with phase `available` when a version is offered (nothing is downloaded), `up-to-date` when not; a check already running is joined |
| `update_download` | – | Install update: downloads and verifies the version on offer, then phase `ready`. Background checks (at launch, daily) download without being asked |
| `update_set_prefs` | `{ auto?: boolean, channel?: "stable" \| "beta" }` | `UpdateInfo`; turning checks on checks at once when due, switching channel drops a download made for the other one |
| `update_restart` | – | installs the downloaded update and reopens Lake; rejected with a sentence while Lake records, imports, downloads a model or syncs a Droplet; a second call while it installs returns quietly |
| `login_item` | – | `{ supported, enabled }`: whether Lake opens when the person logs in. The operating system holds the answer (macOS `~/Library/LaunchAgents/audio.droplet.lake.plist`, Windows the per-user `Run` key, Linux `~/.config/autostart/Lake.desktop`), so the switch shows what will happen. `supported` is false for a copy that was not installed (a developer build), and the switch is hidden |
| `set_login_item` | `{ enabled }` | the same, after the change; rejected with a sentence when the system refuses |
| `device_state` | - | the Droplet on USB (lake-device crate): `{ connected, serial, hello, status, gestures, gestures_error, error }` (`serial` = the Droplet's unique USB serial, its nRF5340 DEVICEID); never fails for "not plugged in". Only polled while the Droplet tab is open |
| `device_set_gestures` | `{ powerOffTenths, rules }` | validates and stores the button gesture map (format 3: power-off hold 3-6 s plus up to 5 rules, each with an optional light {colour, blinks 1-4, length}) on the Droplet (firmware offload command 11), returns the map read back |
| `device_set_preroll` | `{ seconds }` | stores the preroll length on the Droplet (offload command 7 SET_PREROLL, preroll on/off kept); the device refuses lengths outside `preroll_min_s..preroll_max_s` from the status |
| `device_sync` | `{ delete }` | copies every finished clip Lake does not hold to `<library>/droplet/<serial>/`: the device's own bytes under `raw/` (the import moves them into the memory's folder as `original.drp`), a stereo FLAC (+18 dB under a limiter) and a `<clip>.clip.json` note (serial, clip id, recording time, press offset, SHA-256 of the raw bytes), then records it in `synced.txt` and queues its import. With `delete` a clip is removed from the Droplet only after the raw bytes and the FLAC were flushed to the disk and read back identical. A clip is told apart by its stamp (boot count and boot clock), not its number, which the device uses again; no file is overwritten with other content. The sync also sets the Droplet's clock, and places clips stamped before that by the boot clock. A clip stamped before that in an earlier power cycle (the Droplet lost power since, so its clock started again from the last time it knew) is placed just before the Droplet came on again, the latest it can have been recorded, and stays `start_estimated`. Returns at once (also when a sync is already running: the call joins it), progress and a summary arrive as `lake://device-sync` events. `device_state` lists `clips` (with `synced`). The same sync runs by itself when a Droplet appears on USB if `[droplet] auto_sync` is on (default; `delete_after_sync` picks the delete), and is retried if the Droplet could not be reached. Imports enter the timeline before any model runs, dated by when the clip was recorded; copies not yet imported are picked up at start (`imported.txt`) |
| `device_release` | - | lets go of the USB interface (Droplet tab closed) so `droplet_sync.py` can claim it |
| `device_present` | - | `true` if a Droplet is on USB. Lists the bus only, opens and claims nothing, so it is safe to call at any time. Changes arrive as `lake://device-present` (`true`/`false`) from the same watcher that starts the automatic sync; the rail shows it on the Droplet tab (a dot on the icon: green connected, grey not, red when the call fails; and a word beside the name when the open rail is wide enough) |

## Events (`listen`)

| Event | Payload |
|---|---|
| `lake://status` | `Status` |
| `lake://progress` | `{ memory_id, stage, fraction, message }` |
| `lake://recording` | `RecordingStatus`: `starting` on the click, then every 100 ms while recording (`level` is the loudest RMS since the last event, for a waveform), `idle` on stop, `failed` when the microphone cannot open |
| `lake://protecting` | `[done, of]`: files locked so far by `protect_library`, or by `unlock_library` and `unlock_with_touch_id` in a library that is `unfinished`, at most every 100 ms and once at the end |
| `lake://unprotecting` | `[done, of]`: files unlocked so far by `unprotect_library` or `unprotect_with_touch_id`, at most every 100 ms and once at the end |
| `lake://memory-updated` | `id` (string; empty = refresh the list) |
| `lake://model-progress` | `{ id, step?, done, total, finished?, error? }`: `step` is `download` (bytes of the model so far), then `check` (the download is read back and compared with its SHA-256) and, for an archive, `unpack`; `done` and `total` are bytes of that step, so each step counts from 0 to its end. A model made of several files checks each file after its download. The card and Settings name the step, because the unpack of the speech model takes tens of seconds |
| `lake://models-changed` | – |
| `lake://import-duplicate` | `{ id, name }`: a file the user imported was already in the library as memory `id`; sent after the status settles (the app selects it and says so). Not sent for clips Lake imports by itself |
| `lake://update` | `UpdateInfo`, whole, on every change (checking, download progress at most 10 a second, ready, errors) |
| `tauri://drag-drop` | Tauri's own: `{ paths: string[] }` → call `import_paths` |

## Types

```ts
type Status =
  | { state: "ready" }
  | { state: "working"; queued: number; memory_id: string | null; stage: string; fraction: number; message: string }
  | { state: "attention"; message: string; action: string | null };   // action: "download-model" | "retry-model" | "download-router" | null

type UpdatePhase =
  | { state: "idle" } | { state: "checking" } | { state: "up-to-date" }
  | { state: "downloading"; version: string; done: number; total: number | null }
  | { state: "available"; version: string; notes: string; rollback: boolean } // found by update_check; update_download fetches it
  | { state: "ready"; version: string; notes: string; rollback: boolean }   // installs on quit or update_restart
  | { state: "installing"; version: string }
  | { state: "error"; message: string };                                   // one sentence for people

interface UpdateInfo {
  supported: boolean; reason: string | null;        // false for developer builds
  current: string; channel: "stable" | "beta";
  auto: boolean | null;                              // null until the person chose
  consent: "on" | "ask" | "opt-in"; feed_host: string | null; last_checked: string | null;
  phase: UpdatePhase;
}

type RecordingStatus =
  | { state: "idle" }
  | { state: "starting" }
  | { state: "recording"; started_at: string; elapsed_ms: number; level: number; device: string } // level: peak RMS 0..1
  | { state: "failed"; message: string };

interface MemorySummary {
  id: string; dir: string; created_at: string; started_at: string | null; when: string; // RFC 3339 UTC
  duration_ms: number; title: string; labels: string[]; tags: string[]; people: string[];
  summary: string | null; language: string | null; source_kind: "file" | "droplet"; source_name: string | null;
  status: "transcribing" | "labelling" | "done" | "failed";
  added_by?: string[];   // list rows only: the services that wrote something a rule added, "claude" | "chatgpt"
}

interface Memory extends Omit<MemorySummary, "dir" | "when" | "status" | "source_kind" | "source_name"> {
  schema: number; source: { kind: string; original_name?: string; original_path?: string; file?: string;
    press_ms?: number };   // a Droplet clip: where its button was pressed, ms from the start; absent for a file or a clip no press made
  start_estimated: boolean;
  routing: { label: string; score: number; on: boolean; evidence?: { text: string; start_ms: number | null } }[];
  label_overrides: Record<string, boolean>; hook_labels: string[];
  title_by?: string; additions?: { id: string; title: string; text: string; at: string; by?: string }[]; // by: "claude" | "chatgpt", the service that wrote it
  actions: string[]; done?: Record<string, string>; consent: "unknown" | "announced" | "oneparty";
  stages: Record<string, { state: "pending" | "done" | "failed"; at: string; error?: string }>;
  provenance: { lake_version: string; transcriber?: string; transcriber_model?: string; router?: string; route_ms?: number; enricher?: string; transcribe_seconds?: number };
  exports: { target: string; path: string; at: string; sha256: string }[];
  extra: Record<string, unknown>;
}

interface Transcript { schema: number; engine: string; model: string; language: string | null; segments: Segment[] }
interface Segment { start_ms: number; end_ms: number; text: string; speaker: string | null; words: Word[] }
interface Word { start_ms: number; end_ms: number; text: string; confidence: number | null }
interface Peaks { buckets: number; duration_ms: number; values: [number, number][] }  // [min, max] per bucket

interface Config {
  library: { format: number };
  models: { transcriber: string; vad: string; router: string; titler: string; language: string; threads: number };
  export: { enabled: boolean; path: string; folder: string; template: "obsidian" | "markdown"; attach_audio: boolean };
  hooks: { enabled: boolean; timeout_seconds: number };
}

interface ModelSpec { id: string; kind: string; name: string; url: string; sha256: string; size: number; license: string; languages: string[]; notes: string }
```

What the window may reach on its own: the commands on this page, the file and folder pickers
(`dialog`), and through the asset protocol the files inside the library and inside
`<app cache>/playback`, which the backend allows when it starts (`allow_assets`;
`tauri.conf.json` allows none). It has no permission to open a path or an address: the
backend does that (`reveal`, `open_key_page`). On Linux the player's audio comes another
way, held to the same folders (below).

Audio playback: `audioUrl(path)` gives a URL the webview's `<audio>` can play, where `path`
is what `playback_audio` returns (`audio_path` if it fails). On macOS and Windows it is
`convertFileSrc(path)` from `@tauri-apps/api/core` (asset protocol). The player is not given compressed audio: a webview finds a time
in it by guessing from the bitrate, and on macOS a 5-minute Droplet FLAC played about 20 s
behind the time the player reported, so the transcript's highlight ran ahead of the sound
(a guess from the clip's quiet first seconds lands 11 to 26 s early in its second half; the
seek table did not help). In WAV every time is an exact byte, and formats the webview cannot
decode (Ogg/Opus on older macOS) play too. The copy is never the record: the memory's own audio stays
as it was imported.

On Linux the webview's `<audio>` cannot load the asset protocol at all: WebKitGTK before 2.54
gives media to GStreamer, which has no way to read it
([WebKit bug 146351](https://bugs.webkit.org/show_bug.cgi?id=146351)). So on Linux the
backend runs a server for the player (`media_server.rs`), started when Lake opens: a start
that fails is tried again a few times, and if none succeeds nothing plays until Lake is opened
again. It listens on `127.0.0.1` only, on
a port the system picks, and sends a file only to a request that carries a secret made at
each start and names a file inside the folders `allow_assets` is given, links followed.
A connection that sends no request within two seconds is dropped, and at most 32 are
answered at once.
It finds where an opened file really is through `/proc`; where that cannot be read no file
plays, and the log says so.
Before the page's scripts run, the backend puts the server's address and secret in
`window.__LAKE_MEDIA__`, and `audioUrl` builds the URL from it. The webview takes the file
in pieces, ahead of playing and after a seek, and closes each connection itself; a long
recording is not held whole in memory. The page can
play a file through the server and cannot read one. The webview is told to use no proxy
(`bypass_proxy`), so the request, which carries the secret and the file's path, goes to the
server and nowhere else; the page loads nothing from another computer. `tauri.linux.conf.json` carries the one
content-security rule this needs, `http://127.0.0.1:*` in `media-src`; macOS and Windows keep
the rules in `tauri.conf.json`. The server's port is not known when Lake is built, so the
rule lets the page play media from any port of this computer, not only Lake's.

The Linux packages get GStreamer differently. The `.deb` and `.rpm` use the system's, which
the WebKitGTK package they depend on brings in (on Ubuntu its base and good plugins, enough
for WAV). The AppImage carries its own copy of the GStreamer library, which looks for
plugins only inside the AppImage, so `tauri.linux.conf.json` sets
`bundle.linux.appimage.bundleMediaFramework` to put the build machine's plugins there;
without them the player in an AppImage is silent on every computer.

A protected library's audio has no file the window could load: its recordings are locked,
and a plain copy is what protection is there to avoid. There `audio_path` and
`playback_audio` are `memory:<id>`, and the player's URL is
`convertFileSrc(id, "lake-audio")`, the `lake-audio` protocol (`lake-audio://localhost/<id>`,
on Windows `http://lake-audio.localhost/<id>`; `media-src` in `tauri.conf.json` allows only
these besides the asset protocol, and `tauri.linux.conf.json` repeats them). The backend answers it with the recording as WAV from
its memory (a WAV file as it is, any other decoded as the player's copy would be), whole or
in the byte ranges the player asks for, at most 1000 KiB an answer. It holds one recording
at a time, answers only for an unlocked protected library, and writes nothing.

On Linux the player cannot load this protocol either (see above), so there the media server
sends a protected library's recording too: `audioUrl` gives `<server and secret>.memory/<id>`,
an address no file has (a file's goes on with `/`), and the server asks the backend for the
same WAV it holds for the `lake-audio` protocol and sends it from memory, whole or in the
byte ranges asked for. The server can ask only once an unlocked protected library has
started, and it refuses such an address like any other without the secret.
