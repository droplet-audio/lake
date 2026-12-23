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
| `by` | Who caused it: `lake` (Lake's own work), `user` (the person, in the app or with `lake`) or `rule:<id>` (a rule, docs/RULES.md). |
| `cause`, `depth` | The event this one follows from, and how many steps that chain has. An event nothing caused has `null` and 0. A chain ends at 8 steps: a ninth event is refused, and `rule.loop` says so. |
| `data` | Details, per kind. |

## Kinds

| Kind | When | `data` |
|---|---|---|
| `droplet.connected` | A Droplet appears on USB while the app runs | `serials` |
| `clip.synced` | The app copied a clip from a Droplet and verified it | `file` |
| `memory.imported` | A memory enters the library, before any model runs | `source`: `droplet` or `file` |
| `memory.transcribed` | Its words are there (again, after `lake retranscribe`) | |
| `memory.ready` | Lake has finished with it: transcript, speakers, labels if the sorting model is installed, title, note. Once per memory | |
| `memory.changed` | by `rule:<id>`: a rule changed it. `field` is `tags` (with `tag`), `labels` (with `label`), `needs` (with `text`: shown in Needs you), `properties` (with `name`), `additions` (with `id`: a text `memory.add` added), `title` (with `title`: `title.set` set it) or `state` (with `key` and `value`). by `user`: the person changed it. `field` is `label` (with `label` and `on`: true, false or null for "back to Lake"), `title`, `tags`, `speaker` (with `speaker`), `done` (a to-do ticked: `todo`, its text, and `done`: true or false) or `undo` (with `rule`: what that rule added was taken back). by `lake`: its labels came out different when Lake worked on it again (`field`: `labels`), for example once the sorting model was installed | `field`, … |
| `memory.deleted` | The person moved it to the trash, where it stays for 30 days | |
| `hook.ran` | A hook script finished, or was stopped (docs/HOOKS.md) | `hook` (`<event>/<file>`), `ok`, `exit`, `seconds`, `error` |
| `action.ran`, `action.failed` | A rule's action was done, or could not be. A record of the event in `cause`, at the same `depth` | `rule`, `action`, `n` (which of the rule's actions, from 1), `note` (what it did, or why not) ; for a step of a rule that names results (docs/RULES.md) also `state` (`done`, `failed`, or `declined` when the person said not to send it) and `into` (the name of what it made) |
| `action.waiting` | A step of a rule stopped without having run or failed: it waits for the person's yes before it sends (`state`: `waiting`), it takes minutes and was left for the background (`queued`), or Lake quit while its program ran, so nobody knows (`unknown`). The values it would send are never in the log | `rule`, `action`, `n`, `note`, `state` |
| `connector.called` | A connection reached for its service, or Lake refused to let it (docs/CONNECTIONS.md). One per call, by `rule:<id>`, `plugin:<name>` or `user`. Never what was sent or what came back | `connection`, `action`, `rule`, `plugin`, `host`, `requests`, `bytes_out`, `result` (the HTTP status of the last request; `refused` for a host the connection did not declare, with `bytes_out` 0; `network` when nothing answered; `failed` when the service answered and the answer could not be used), `meter` (the daily cap it counts under), `counts` (false for a check that is not held against the cap) |
| `rule.loop` | A chain reached 8 steps and the next event was not written | `rule`, `event` (the kind left out) |
| anything else, such as `shopping.changed` | A rule's `emit` action. Never in one of Lake's families: `memory.`, `droplet.`, `clip.`, `hook.`, `action.`, `rule.`, `plugin.`, `connector.`, `lake.` | what the rule put there |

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
- **Rules hear every event once.** Whichever program wrote an event hands it to the rules when it
  has finished what it was doing; the app also catches up when it starts.
- **Both programs write it.** The app and `lake` append to the same log. Device events
  come from the app only.
