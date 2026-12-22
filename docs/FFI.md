# Lake's core from another language (`lake-ffi`)

`crates/lake-ffi` is Lake's core as a C library, for a host that is not Rust. Today that is
the iOS demo app ([IOS.md](IOS.md)). It is the same code the desktop app and `lake` run:
library, index, pipeline, rules, edits. It has no speech engine of its own; the host gives
one as a function.

The contract is `crates/lake-ffi/include/lake_ffi.h`: three symbols.

```c
char *lake_call(const char *method, const char *args_json,
                lake_transcribe_fn transcribe, void *ctx);
void lake_free(char *answer);
typedef char *(*lake_transcribe_fn)(void *ctx, const float *pcm, size_t n);
```

`lake_call` runs one method. Arguments and answer are JSON; the answer is
`{"ok": <result>}` or `{"error": "<what went wrong>"}` and never NULL. A call blocks for as
long as the work takes. The host's recogniser gets mono 16 kHz samples and returns a
transcript in the shape of `transcript.json` (`language`, `segments` with `start_ms`,
`end_ms`, `text`, `words`), in memory from `malloc`, or NULL if it failed. It is called on
the calling thread, before `lake_call` returns.

This interface only grows: methods and fields are added, not renamed or removed.

## Methods

Every method takes `library`, the library folder. Methods marked ♪ need the recogniser,
and take `engine` and `model`, the names `memory.json` records for it.

| Method | Arguments | Result |
|---|---|---|
| `library.open` | | `library`, `lake_version`, `memories`. Makes the folder if needed; rebuilds the index from the files if they disagree |
| `clip.held` | `serial`?, `clips`: [`id`, `start`, `bytes`, `flags`, `stamp`?: {`boot_id`, `boot_ms`}] | one boolean per clip: is it in the library's clip ledger |
| `clip.preview` ♪ | `scratch`, `path`, `clip`, `serial`?, `device`?, `now_unix` | a brief and `timings`, from one microphone's stream (`READ_CHANNEL`, droplet-device `docs/BLE.md`). Adds nothing to the library: it is a real import into `scratch`, a folder outside the library that is emptied, with the library's settings and rules |
| `clip.import` ♪ | `path`, `clip`, `serial`?, `device`?, `now_unix` | `memory` (a brief), `duplicate`, `whole`, `flac`, `raw`, `raw_sha256`, `timings`. Keeps the clip as the desktop's sync does (below), then imports it |
| `audio.import` ♪ | `path` | `memory`, `duplicate`, `timings`: `lake import` |
| `memories.list` | `limit`? (200) | briefs, newest first |
| `memory.get` | `id` | `brief`, `audio` (path), `transcript`, `peaks`, `memory` (`memory.json`) |
| `memory.set_title` | `id`, `title` | the brief |
| `memory.set_label` | `id`, `label`, `on`: true, false or null (as Lake decides) | the brief |
| `memory.delete` | `id` | null |

`clip` is a line of the Droplet's clip list: `id`, `start` (Unix seconds), `duration_ms`,
`bytes`, `flags`. `device` is the Droplet's `boot_id` and `boot_ms` when asked, with
`now_unix` the host's clock then: they place a clip whose clock was not set.

A brief is `id`, `title`, `labels`, `tags`, `when`, `start_estimated`, `duration_ms`,
`status`, `source` (`droplet` or `file`) and `text`. `timings` is `total_ms`,
`recogniser_ms` (inside the host's function), `stages_ms` by pipeline stage, and for
`clip.import` `store_ms`.

## What `clip.import` keeps

The same as the desktop's Droplet sync (`apps/desktop/src-tauri/src/clip_sync.rs`), so a
library filled by a phone reads like one filled over USB: under
`<library>/droplet/<serial>/` the raw clip in `raw/`, read back and compared before it is
counted; the FLAC with both microphones; `<clip>.clip.json`; a line in `synced.txt`. The copy
step is written twice for now (`crates/lake-ffi/src/store.rs` and `clip_sync.rs`);
`crates/lake-ffi/tests/bridge.rs` holds them to the same result. Nothing here deletes from a
Droplet: the phone never sends that command.

Labels come from the rules ([RULES.md](RULES.md)). The learned router is not in this build,
so its stage stays pending, as on a computer without the router model.
