# Hooks

A hook is a script of yours that Lake runs when something happens to a memory. Hooks are how
Lake is extended without changing Lake: tag a memory, copy its note somewhere, send it to
another app. The code is `crates/lake-core/src/hooks.rs`; examples are in
[hooks/examples](../hooks/examples).

## Where they live and when they run

`<library>/hooks/<event>/` (the library is `~/Lake` unless set otherwise). Every executable
file in the folder runs, one after another in file-name order, so `10-tag.sh` runs before
`20-copy.py`. To install a hook, copy it there and `chmod +x` it. To switch one off, remove
the executable bit.

| Event | When | What Lake does with the answer |
|---|---|---|
| `on-transcript` | each time a memory has been transcribed, before speakers, labels and the note | nothing: the hook can read, its answer is ignored |
| `on-memory` | once per memory, after the note is written and exported | merges it into the memory (below) |
| `on-import`, `on-export` | never: the folders are made, nothing runs them yet | |

`[hooks]` in `lake.toml` holds `enabled` (default true) and `timeout_seconds` (default 60);
`lake config set hooks.enabled false` turns every hook off.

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
| 2 | Reserved for "do not export this memory". Not a failure; see the gaps below. |
| anything else, or no exit within the time limit | A failure: logged as a warning, nothing merged. |

The JSON an `on-memory` hook may print, every field optional:

```json
{ "tags": ["from-hook"], "labels": ["reminder"], "properties": { "reviewed": "no" } }
```

- `tags` are added to the memory's tags.
- `labels` are added by id (`memory`, `conversation`, `reminder`, `research`). Ids Lake does
  not know are dropped. `category` (one name, older hooks) is read the same way.
- `properties` land in the memory and in the note's properties. A later hook overwrites an
  earlier one's key.

## The rules, and what enforces them

Lake enforces these in code, and `crates/lake-core/tests/hooks.rs` holds one test per rule, so
CI fails when one stops being true.

1. **A hook can never break a memory.** Whatever a hook does (fails, hangs, prints rubbish,
   cannot start), the memory is finished and every other hook still runs.
2. **A hook has a time limit.** Past `timeout_seconds` it is killed and counts as a failure.
3. **Only a clean exit changes anything.** Output is merged only on exit 0 with valid JSON.
4. **A hook can add, never take away.** It cannot remove a tag or a label, or edit the
   transcript or title through its answer.
5. **The person wins.** A label they turned off by hand stays off, whatever a hook says.
6. **Only the person's own scripts run.** Lake runs executable files from the library's hooks
   folder and nothing else. It never downloads, installs or updates a hook.
7. **The same input for every hook**: the JSON above, the four variables, the memory's folder.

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

- **Exit 2 does not stop the export.** `on-memory` runs after the export, and the pipeline
  does not act on a veto. The export has already happened.
- **`on-import` and `on-export` never fire**, and an `on-transcript` answer is ignored, with
  its failures not even logged.
- **Failures are only in the log.** The app shows neither which hooks are installed nor that
  one failed; `lake doctor` only counts them.
- **`on-memory` runs once.** A hook that failed is not tried again by `lake resume`.
- **A killed hook's children survive.** The time limit stops the script, not programs it
  started.
- **On Windows every file in the folder counts as executable**, and there is no test there.
