# Events

Lake writes down what happens in a library, in order, in one log. Rules, hooks and plugins
react to it, and so can your own scripts. The code is `crates/lake-core/src/events.rs`.

```sh
lake events                       # everything in the log, one JSON line each, oldest first
lake events --after 120           # only what came after event 120
lake events --kind memory.ready   # only one kind
lake events --follow              # keep running and print events as they happen
```

## An event

```json
{ "seq": 121, "at": "2026-12-21T19:44:40Z", "kind": "memory.ready", "memory_id": "01K…",
  "by": "lake", "cause": null, "depth": 0, "data": {} }
```

| Field | Meaning |
|---|---|
| `seq` | Its place in the log. Grows by at least one each time and is never used twice. Remember the last one you handled and ask for `--after` it. |
| `at` | When, UTC. |
| `kind` | What happened (below). |
| `memory_id` | The memory it is about, or `null`. |
| `by` | Who caused it: `lake` (Lake's own work) or `user` (the person, in the app or with `lake`). |
| `cause`, `depth` | The event this one follows from, and how many steps that chain has. An event nothing caused has `null` and 0. A chain ends at 8 steps: a ninth event is refused. |
| `data` | Details, per kind. |

## Kinds

| Kind | When | `data` |
|---|---|---|
| `droplet.connected` | A Droplet appears on USB while the app runs | `serials` |
| `clip.synced` | The app copied a clip from a Droplet and verified it | `file` |
| `memory.imported` | A memory enters the library, before any model runs | `source`: `droplet` or `file` |
| `memory.transcribed` | Its words are there (again, after `lake retranscribe`) | |
| `memory.ready` | Lake has finished with it: transcript, speakers, labels if the sorting model is installed, title, note. Once per memory | |
| `memory.changed` | by `user`: the person changed it. `field` is `label` (with `label` and `on`: true, false or null for "back to Lake"), `title`, `tags`, `speaker` (with `speaker`) or `done` (a to-do ticked: `todo`, its text, and `done`: true or false). by `lake`: its labels came out different when Lake worked on it again (`field`: `labels`), for example once the sorting model was installed | `field`, … |
| `memory.deleted` | The person moved it to the trash | |
| `hook.ran` | A hook script finished, or was stopped (docs/HOOKS.md) | `hook` (`<event>/<file>`), `ok`, `exit`, `seconds`, `error` |

Asking for what is already so (the same title again, a memory deleted twice, the same file
imported twice) is not an event.

## What you can rely on

- **Order.** Events are read back in the order they happened.
- **Only additions.** A kind or a field is never renamed or removed without a deprecation
  note in CHANGELOG.md for one release. New kinds and new fields in `data` appear: ignore
  what you do not know.
- **90 days.** Older events are removed. Nothing Lake does depends on old events.
- **Not the truth.** The log lives in `lake.sqlite` and records that things happened, not
  what the library holds. The files do. `lake reindex` keeps the log; deleting
  `lake.sqlite` loses it and nothing else.
- **Both programs write it.** The app and `lake` append to the same log. Device events
  come from the app only.
