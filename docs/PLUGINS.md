# Plugins

A plugin gives rules more to do. It is a folder with a manifest that names the actions it
offers and the program behind each one. A rule then uses an action by its id, like Lake's
own (docs/RULES.md). The code is `crates/lake-core/src/plugins.rs`.

```sh
lake plugins   # every plugin, whether it is loaded, its actions and how each last went
lake needs     # what is waiting for you (the first plugin, below)
```

## The manifest

`<library>/plugins/<folder>/plugin.toml`:

```toml
name = "system-reminders"
version = "0.2.0"
os = ["macos", "linux"]

[[action]]
id = "reminders.add"
title = "Add to my reminders app"
run.macos = "./macos/add-reminder"
run.linux = "./linux/add-reminder"
undo.macos = "./macos/remove-reminder"
```

| Key | Meaning |
|---|---|
| `name`, `version` | For people. |
| `os` | The systems it runs on: any of `macos`, `windows`, `linux`. Lake does not load a plugin that leaves out the computer it is on. It is listed as "not for this system", and a rule that uses one of its actions is reported by `lake rules`. |
| `uses` | The connections its programs call through `lake connect call`, such as `["anthropic"]` ([CONNECTIONS.md](CONNECTIONS.md)). Lake refuses a call to one it did not list, and does not load a plugin that names a connection Lake does not have. |
| `network` | Leave it out, or `false`. A plugin that says `true` is not loaded: nothing in Lake sends your recordings anywhere, and a plugin may not either. |
| `[[action]]` `id`, `title` | The name rules use, and the name people see. An id is offered by one plugin: the first folder by name wins. |
| `run` | The program, relative to the folder: one for every system (`run = "./add"`) or one each (`run.macos = …`). One plugin can so carry a version per system. |
| `undo` | Optional: the program that takes back what `run` did outside Lake. |

On Windows a program is an `.exe`, `.cmd` or `.bat` file; elsewhere any executable file.

## What a program gets and may answer

The same as a hook (docs/HOOKS.md): the memory as JSON on stdin, the memory's folder as
working directory, the `LAKE_…` variables, the same exit codes and time limit, and the same
answer on stdout (`tags`, `labels`, `properties`). On top of that, stdin holds:

| Field | Meaning |
|---|---|
| `event` | `action`, or `undo` |
| `action` | The action's id. |
| `args` | What the rule wrote beside the action, with every `{{ … }}` filled in: `{ action = "reminders.add", list = "Home" }` gives `{ "list": "Home" }`. |
| `rule` | The rule's id. |
| `trigger` | The event that started the rule (docs/EVENTS.md). |
| `undo` | For `undo`: what `run` answered under `undo`, handed back untouched. |

A `run` program that did something outside Lake (made a reminder, wrote a file) can answer
`"undo": <anything>`: an id, a path, whatever its `undo` program needs to find it again.

A `run` program can also answer `"result"`: what it made, for the rule's later steps. A
rule names it with `into` on the action and uses it as `{{ name }}` or `{{ name.Field }}`
(docs/RULES.md, "Steps and results"). Text is a document; an object with a `body` is a
document too (`title`, `body`, `sources`, `assumed`); any other object is fields by name.
Without `into` on the action the result is dropped.

## What you can rely on

1. **A plugin can add, never take away.** Its answer is merged like a hook's: tags, labels
   and properties are added, a label the person turned off stays off, and nothing can be
   removed or edited through it.
2. **Undo takes back exactly what was added.** Lake notes what each action added to the
   memory (`runs` in `memory.json`). `lake rules undo <memory> <rule>` removes those tags,
   labels, properties and Needs-you items, and runs the plugin's `undo` program with what it
   asked for. If that program fails, nothing is taken back. The rule has still acted on the
   memory and will not act on it again.
3. **A plugin can never break a memory**, like a hook: it fails, hangs or prints rubbish,
   and the action is recorded as failed (`action.failed`, `lake plugins`).
4. **Nothing leaves the computer.** Every plugin is held to Lake's promise.
5. **Installed by hand.** Lake never downloads, installs or updates a plugin. A plugin is
   not fenced in: it runs with your rights. Install only what you would run yourself.
6. **`lake rules test` never starts a plugin's program.** It names it.

## Inside Lake

Plugins that ship with Lake carry the same kind of manifest and are compiled in, so they need
no interpreter on any system.

### needs-you

`needs-you.add` ("Show in Needs you") puts a line in front of you until you tick it off.

```toml
then = [{ action = "needs-you.add", text = "Buy {{ match.item }}" }]
```

Without `text` it shows the memory's title, unless Lake already heard things to do in the
memory: those are in Needs you by themselves. The line is kept in the memory (`needs` in
`memory.json`), listed by `lake needs` with the to-dos Lake heard, written into the note as a
checkbox, and ticked off like a to-do: `lake done <memory> "<text>"`.

One rule ships switched on and uses it:

```toml
[[rule]]
id = "default.reminders"
title = "Reminders show in Needs you"
when = ["memory.ready", "memory.changed"]
if = { labels.has = "reminder" }
then = [{ action = "needs-you.add" }]
```

`lake rules off default.reminders` switches it off.

### notes

`note.append` ("Add a line to a note") keeps a running note: one line per memory.

```toml
then = [{ action = "note.append", note = "Reading list", line = "{{ title }}" }]
```

`note` is a plain name, no folders in it. The line, the memory's title unless `line` says
otherwise, is written as `- <line> (<day>)` at the end of `<library>/notes/<note>.md`, and of
`<notes folder>/<export folder>/<note>.md` too when exporting to a notes folder is on. A
line that is already there is not added twice. The note is yours as well: Lake only adds
lines to it and never rewrites what is there. `lake rules undo` takes the line out again.

No rule that ships with Lake uses it. One of your own would read:

```toml
[[rule]]
id = "reading-list"
if = { text.any_of = ["look up", "look into"] }
then = [{ action = "note.append", note = "Reading list" }]
```

### scripts

`script.run` ("Run one of my scripts") starts a program of yours without a manifest.

```toml
then = [{ action = "script.run", script = "to-calendar.sh", calendar = "Home" }]
```

Only a file directly inside `<library>/scripts/` can be named. It gets and may answer what a
plugin's program does (above), within the hooks time limit, and Lake takes back what it
added on undo. On Windows it must be an `.exe`, `.cmd` or `.bat`.

`lake rules test` writes to no note and starts no script: it says what would be done.

In a protected library (docs/VAULT.md) a plugin's program and a script of yours run as they
do in a plain one, whenever the library is unlocked. They are told about a plain copy of
the memory's folder, which Lake makes for the run and takes the new and changed files back
from, as it does for a hook ([HOOKS.md](HOOKS.md)). `LAKE_LIBRARY` still names the library.

## Not there yet

- On Windows a plugin cannot be a PowerShell or Python script by itself: wrap it in a `.cmd`.
- A program is only started, and a note only added to, for an event about a memory.
- No plugin for a reminders app (Apple Reminders and the like) yet.
- A program that runs `lake` itself (`lake connect call`, say) in a protected library is
  asked for the passphrase by it.
