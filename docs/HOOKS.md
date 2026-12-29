# Hooks

A hook is a script of yours that Lake runs when something happens to a memory. Hooks are how
Lake is extended without changing Lake: tag a memory, copy its note somewhere, send it to
another app. The code is `crates/lake-core/src/hooks.rs`; examples are in
[hooks/examples](../hooks/examples).

## Where they live and when they run

`<library>/hooks/<event>/` (the library is `~/Lake` unless set otherwise). Every executable
file in the folder runs, one after another in file-name order, so `10-tag.sh` runs before
`20-copy.py`. To install a hook, copy it there and `chmod +x` it. To switch one off, remove
the executable bit. On Windows there is no such bit: files ending in `.exe`, `.cmd` or `.bat`
run and everything else in the folder is left alone.

| Event | When | What Lake does with the answer |
|---|---|---|
| `on-import` | once per memory, when its audio is in the library, before any model runs | merges it into the memory (below) |
| `on-transcript` | each time a memory has been transcribed, before speakers, labels and the note | merges it |
| `on-export` | each time Lake is about to write the memory's note to your notes folder | merges it; exit 2 holds the note back |
| `on-memory` | once per memory, after the note is written and exported | merges it |

`[hooks]` in `lake.toml` holds `enabled` (default true) and `timeout_seconds` (default 60);
`lake config set hooks.enabled false` turns every hook off.

In a protected library (docs/VAULT.md) hooks run as they do in a plain one, whenever the
library is unlocked. The files of a memory are locked files there, which a script cannot
read, so Lake gives the event's hooks a plain copy of the memory's folder:

- The copy is in a folder of Lake's own outside the library, under the memory folder's name.
  `memory_dir`, every path in `files`, the working directory and `LAKE_MEMORY_DIR` name the
  copy. `library` names the library, where everything but `lake.toml`, `hooks/`, `plugins/`,
  `scripts/`, `rules/`, `prompts/` and `models/` is locked files.
- When the event's last hook has ended, every file a hook made or changed in the copy is
  written into the memory's folder, locked, and the copy is removed. A file a hook removed
  from the copy stays in the library, and a change to the recording is not taken: source
  audio is never modified. The same holds for `original.drp`, a Droplet clip's own bytes.
- A hook that runs `lake` itself (`lake label`, `lake show`) is not asked for the
  passphrase: Lake gives the hook a pass in `LAKE_PASS`, which the hook's `lake` and what
  the hook starts inherit. It opens this library for as long as the event's hooks run and
  nothing after that. `lake protect`, `lake unprotect` and `lake passphrase` do not take
  it. A plain library sets no `LAKE_PASS`.

Where the copy is, and what is on the disk while a hook runs: docs/VAULT.md.

`lake hooks` lists the installed hooks and how each last went. A hook that failed for a memory
is tried again by `lake resume <id>` (Try again in the app); hooks that worked are not run
again by it.

## What a hook gets

The event as JSON on stdin:

```json
{
  "event": "on-memory",
  "lake_version": "0.1.1",
  "library": "/Users/you/Lake",
  "memory_id": "01K…",
  "memory_dir": "/Users/you/Lake/memories/2026/12/21/…",
  "memory": { "…": "all of memory.json: title, labels, tags, people, duration_ms, …" },
  "files": { "memory_json": "…", "transcript_json": "…", "memory_md": "…", "source": "… or null" }
}
```

It runs with the memory's folder as its working directory and with `LAKE_EVENT`,
`LAKE_MEMORY_ID`, `LAKE_MEMORY_DIR` and `LAKE_VERSION` set.

## What a hook may answer

| Exit | Meaning |
|---|---|
| 0 | Fine. JSON on stdout, if any, is merged into the memory. |
| 2 | From an `on-export` hook: do not export this memory. Not a failure. Elsewhere it means nothing more than 0 without an answer. |
| anything else, or no exit within the time limit | A failure: logged as a warning, nothing merged. |

The JSON a hook may print, every field optional:

```json
{ "tags": ["from-hook"], "labels": ["reminder"], "properties": { "reviewed": "no" } }
```

- `tags` are added to the memory's tags.
- `labels` are added by id (`memory`, `conversation`, `reminder`). Ids Lake does
  not know are dropped. `category` (one name, older hooks) is read the same way.
- `properties` land in the memory and in the note's properties. A later hook overwrites an
  earlier one's key.

## The rules, and what enforces them

Lake enforces these in code, and `crates/lake-core/tests/hooks.rs` holds one test per rule, so
CI fails when one stops being true.

1. **A hook can never break a memory.** Whatever a hook does (fails, hangs, prints rubbish,
   cannot start), the memory is finished and every other hook still runs.
2. **A hook has a time limit.** Past `timeout_seconds` it is stopped, with every program it
   started (macOS and Linux), and counts as a failure.
3. **Only a clean exit changes anything.** Output is merged only on exit 0 with valid JSON.
4. **A hook can add, never take away.** It cannot remove a tag or a label, or edit the
   transcript or title through its answer.
5. **The person wins.** A label they turned off by hand stays off, whatever a hook says.
6. **Only the person's own scripts run.** Lake runs executable files from the library's hooks
   folder and nothing else. It never downloads, installs or updates a hook.
7. **The same input for every hook**: the JSON above, the four variables, the memory's folder.
8. **Every run is on record.** How a hook went for a memory is kept in its `memory.json`
   (`runs`, under `hook:<event>/<file>`) and in the event log (`hook.ran`, docs/EVENTS.md).
   A failure never marks the memory as failed.
9. **An `on-export` hook can hold a memory back.** Exit 2 and the note is not written, however
   the export was asked for: after import, after an edit, or by Export all. A note written
   before the hook said no stays where it is. The hook is asked each time, so it can run more
   than once for a memory.

A hook is still an ordinary program with the person's full rights: it can read and change any
file and use the network. Lake's promise that nothing leaves the computer
([NETWORK.md](NETWORK.md)) covers Lake, not the scripts someone installs. That is why rule 6
has no exception.

## Changing the hook contract

The JSON a hook gets and may answer, the events and the exit codes are a public interface:
people's scripts depend on it. A change to any of them

- updates this file and adds or changes a test in `tests/hooks.rs` in the same pull request;
- only adds: a field or an event is never renamed or removed without a deprecation note in
  CHANGELOG.md for one release;
- gets a line under Unreleased in CHANGELOG.md.

## Not enforced yet

Known gaps between the intended contract and the code. Do not rely on these until they are
fixed, and remove a line here in the pull request that fixes it.

- **The app does not show hooks yet.** `lake hooks` and `memory.json` do.
- **On Windows the time limit stops the hook but not programs it started**, and a hook cannot
  be a PowerShell or Python script by itself: wrap it in a `.cmd`.
