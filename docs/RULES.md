# Rules

A rule says: when this happens, and this holds, do that. Rules are plain files in your
library. Lake reads them, never writes them, and nothing in them leaves the computer. The
code is `crates/lake-core/src/rules/`.

```toml
# ~/Lake/rules/mine.toml
[[rule]]
id = "ideas"
if = { text.any_of = ["note to self", "idea for"] }
then = [{ action = "tag.add", tag = "idea" }]
```

```sh
lake rules                    # every rule, on or off, and what is wrong with any
lake rules check              # read every file thoroughly; exits 1 on an error
lake rules test <memory>      # what the rules would do with a memory, without doing it
lake rules try <memory> <rule>   # one rule tried on a memory whether or not its condition holds: what each step would make and send
lake rules explain <memory>   # what they did to it, and why each holds or not, line by line
lake rules off <rule>         # switch one off (on: back on); kept in lake.toml, not in your file
lake rules undo <memory> <rule>   # take back what a rule added to a memory
lake rules log [<memory>]         # what rules did, newest first
lake rules run                # hand the rules any event they have not seen yet, and go on with runs cut short
lake rules retry <memory> <rule> [--step N]   # run a rule's steps again, from where it stopped or from step N
lake rules done <memory> <rule>   # a step that may have been done when Lake stopped was done: go on
lake rules approve <memory> <rule> [--set "Name=value"] [--stop-asking]   # say yes to a step that waits before it sends
lake rules reject <memory> <rule>   # say no: the rule ends there for this memory
lake rules ask <rule> <step>      # make a step ask again after --stop-asking
```

## A rule

Every file `<library>/rules/*.toml` holds any number of `[[rule]]` tables.

| Key | Meaning |
|---|---|
| `id` | Its name: lower-case letters, digits, `-`, `_`, with dots between parts. Unique in the library. |
| `title` | Optional, for people. |
| `when` | The events that start it (docs/EVENTS.md). Left out: `["memory.ready"]`. |
| `priority` | Rules started by one event run highest first, then by id. Left out: 0. |
| `if` | The condition. Left out: always. |
| `then` | One or more actions, done in order. |

A rule with a mistake is left out and reported by `lake rules`; the others run.

## Conditions

A condition asks one thing of one field: `text.any_of = [...]`. Things side by side must all
hold. `all = [...]`, `any = [...]` and `not = {...}` combine conditions to any depth.

```toml
[rule.if]
all = [
  { any = [{ text.any_of = "list:shopping-words" }, { text.matches = '(?i)\badd (?P<item>.+?) to my list\b' }] },
  { not = { labels.has = "conversation" } },
  { duration = { gt = 5, lt = "10m" } },
]
```

| Field | What it is |
|---|---|
| `text` | Everything said in the memory. |
| `title`, `language` | As shown. |
| `labels`, `tags` | Lists. |
| `source` | `droplet` or `file`. |
| `duration` | Its length. Compared in seconds, or as `"90s"`, `"5m"`, `"1h30m"`. |
| `time` | The time of day it was recorded, on this computer's clock: `"07:30"`. |
| `about_me` | What you wrote about yourself in `<library>/about-me.md`, for prompts: `{{ about_me }}`. Empty when there is no such file. |
| `properties.<name>` | What a hook stored (docs/HOOKS.md). |
| `state.<name>` | What a rule stored about this memory. |
| `library.<name>` | What a rule stored for the whole library. |
| `event.<name>` | The event that started the rule: its `data`, plus `event.kind` and `event.by`. |

Who is speaking and how the button was pressed cannot be asked yet: Lake is not sure enough
of either.

| Operator | Holds when | For |
|---|---|---|
| `is`, `is_not` | the value is exactly this (numbers as numbers) | everything but lists |
| `in` | it is one of these | everything but lists |
| `has`, `has_any`, `has_all` | the list holds this, one of these, all of these | `labels`, `tags` |
| `any_of`, `all_of`, `none_of` | these words or phrases are in it | text of any kind |
| `matches` | this regular expression matches it | text of any kind |
| `gt`, `lt`, `between` | it is more, less, or from the first to the second | numbers, `duration`, `time` |
| `exists` | it has a value (`true`) or has none (`false`) | everything |

**Words and phrases** match whole words only, whatever the case, accents, apostrophes or
punctuation: `"dont forget"` finds "Don't forget," and `"cafe"` finds "Café", but `"art"`
does not find "start". A value is a phrase, a list of phrases, or `"list:<name>"`: the file
`rules/lists/<name>.txt`, one phrase per line, `#` for comments, shared by every rule that
names it. Lists and phrases can be mixed: `["milk", "list:shopping-words"]`.

**Regular expressions** use the syntax of Rust's `regex` crate. A match takes time in
proportion to the text, whatever the pattern, so no rule can hang Lake; the price is no
look-around and no back-references. Write `(?i)` to ignore case. A named group
`(?P<item>…)` is handed to the rule's actions as `{{ match.item }}`.

`time.between = ["22:00", "06:00"]` wraps past midnight.

## Actions

| Action | Does | Takes |
|---|---|---|
| `tag.add` | adds a tag | `tag` |
| `label.add` | turns a label on, unless the person turned it off | `label` |
| `title.set` | gives the memory a title, unless the person typed one: theirs stays. The first line of what it is handed, at most 120 characters. Lake's own titling leaves a rule's title alone | `title`, such as `"{{ report.title }}"` |
| `memory.add` | adds a text to the memory, kept in `memory.json` under `additions` and shown on the memory's Added tab. When the text is what Ask Claude or Ask ChatGPT wrote, the addition keeps which (`by`: `claude` or `chatgpt`), the tab is "Added by Claude" or "Added by ChatGPT", and the memory's row in the lists carries a small mark. What was said is not touched | `text` (Markdown, such as `"{{ report }}"`), `title` |
| `state.set` | stores a value about this memory, or about the library with `scope = "library"` | `key`, `value`, `scope` |
| `emit` | says something happened, for other rules to pick up | `event`, `data` |

**Keeping an answer.** `title.set` and `memory.add` are how a report from `anthropic.ask` or
`openai.ask` stays with the memory: name the report with `into` and hand it on
(`title = "{{ report.title }}"`, `text = "{{ report }}"`). The rule builder joins them up by
itself: it names what Ask Claude makes `claude` and what Ask ChatGPT makes `chatgpt` (a second
one `claude2`), shows them as "Claude response" and "ChatGPT response", and a step that keeps a
response takes the one just above it unless you pick another. Undo takes the added text away and puts the old title back, unless the title was
changed since.

**A label or a tag?** A label says what kind of memory this is: it has a colour, its own
list on the rail and its own group in Today, and the person can turn it on or off. A tag is
only a keyword. Nothing is sorted by it, but it finds the memory again (`#idea` in the app's
search, `lake list --tag idea`) and another rule can test it (`tags.has = "idea"`).

Connections offer actions that reach a service you set up ([CONNECTIONS.md](CONNECTIONS.md)):

| Action | Does | Takes | Makes |
|---|---|---|---|
| `anthropic.ask` | asks Claude and keeps the answer | `prompt` (what Claude should do, with `{{ … }}` for what it should read; a prompt that names nothing of the memory gets what was said added under it), `search = true` to let Claude search the web | a document: title, Markdown text, the pages it cites, what it assumed |
| `openai.ask` | asks ChatGPT (OpenAI's models, with your own API key) and keeps the answer | the same as `anthropic.ask` | the same kind of document |

Plugins offer more actions (docs/PLUGINS.md): `needs-you.add`, `note.append` and
`script.run` ship inside Lake, and `lake plugins` lists the rest. Whatever else a rule writes beside a plugin's action is handed
to it.

Lake starts every library with four rules: `default.remind-me` (a memory where you say
"remind me", "set a reminder" or "don't let me forget" gets the label Reminder, whatever the
router made of it), `default.reminders` (a memory labelled
Reminder shows in Needs you), `default.reading-list` (a memory labelled Research gets a line
in the note "Reading list") and `default.ideas` (a memory where you say "note to self" gets
the label Notes to self). Each can be switched off like any rule.

`label.add` takes one of Lake's four labels or one of the person's own (`lake labels`,
kept in `lake.toml` as `[[labels]]`); a label that does not exist is an error in the rule.

## Rules made in the app

The Rules page's New rule writes `rules/app.toml`, and only that file: an ordinary rule file
that Lake rewrites whole on every save, so it is not the place for rules written by hand.
The form holds a plain rule: tests of one field each, joined by "and" and "or" where "and"
binds tighter (`a and b or c and d` is `(a and b) or (c and d)`), and actions whose
arguments are text. `lake rules save <file|->` takes the same rule as JSON, the tests as
groups: every test of a group must hold and one group is enough (`{ "id": "", "title": "…",
"groups": [[{ "field": "text", "op": "any_of", "values": ["buy"] }]], "then": [{ "action":
"label.add", "args": { "label": "shopping" } }] }`; an empty id makes a new rule) and `lake rules remove <rule>` deletes
one. A save that would not compile is refused and the file is left as it was. A rule on
labels, tags or the title is also checked when the memory changes, so it sees a label
another rule or the person gave. Rules in other files are shown on the page as a sentence
when they are plain enough, but are changed in their file.

Text given to an action may use `{{ … }}`: any field above (`{{ title }}`,
`{{ state.item }}`, `{{ event.item }}`) or a capture (`{{ match.item }}`). A field without a
value comes out empty.

An action that cannot be done (a tag that came out empty, a memory that is gone) fails. The
rule's later actions are then skipped, unless the failed one says `on_error = "continue"`.

An event a rule emits is named `<something>.<something>`, lower case, and not in one of
Lake's families (`memory.`, `droplet.`, `clip.`, `hook.`, `action.`, `rule.`, `plugin.`,
`lake.`). It is about the same memory as the event that started the rule.

## Steps and results

A step can name what it makes with `into`, and the steps below it can use that. A rule
stays a straight list, done top to bottom.

```toml
[[rule]]
id = "skis"
if = { labels.has = "research" }

[[rule.then]]
action = "script.run"
script = "find-deals"
into   = "report"

[[rule.then]]
action = "needs-you.add"
text   = "Deals are in: {{ report.title }}"
```

- `into` is letters, digits and `_`, unique in the rule, and not a word `{{ … }}` already
  means (`title`, `text`, `state`, …). Only an action that makes something takes it:
  `script.run` and the actions of plugins, whose programs hand back a `result`
  (docs/PLUGINS.md).
- `{{ report }}` is the whole result as text. `{{ report.title }}` is one field of it.
- A result is a **document** (Markdown with a small header: `title`, `sources`, what was
  `assumed`; its fields are `title`, `body`, `sources`, `assumed`) or **fields** (named
  values, each with the sentence it was read from and who filled it, when known).
- `lake rules check` refuses, by name: a step that reads a later step's result or a result
  no step makes, two steps with one name, `into` on an action that makes nothing, and a
  step holding `if`, `else`, `branch`, `then`, `for_each`, `loop`, `repeat` or `parallel`
  with steps or a condition inside. There are no branches, loops or parallel steps:
  another rule, or an event handed on with `emit`, does that.

A rule with no `into` runs exactly as before; the rest of this section is about rules
that have one.

**Files are the truth.** Each result is written into the memory's folder before the next
step starts: `runs/<rule id>/<step>-<name>.md` for a document, `.json` for fields. A later
step reads the file as it is then, so what you change in it is what gets used. The memory's
`runs` gains, per step, its `state` (`done`, `failed`, `unknown`, `waiting`, `declined`;
`started` while a program runs), the `result` file, the `values` file of a step that
sends, the `event` that started the run and how many `steps` the rule had.

**A step that fails** stops the rule there and shows in Needs you, saying which step and
why. The results so far are kept. `lake rules retry <memory> <rule>` runs that step and
the ones below again; `--step N` starts higher up. What those steps added before is taken
back first, and the steps above are not run again.

**A run cut short** (Lake quit, the computer slept) goes on by itself at its first step
that is not done, when Lake next starts or on `lake rules run`. The exception is a step
that had started a program: nobody can tell whether it finished, so Lake never starts it
a second time by itself. The step becomes `unknown` and Needs you asks you to check, then
`lake rules retry` it or tell Lake it was done with `lake rules done`. A run is not
continued when the rule has a different number of steps than when it began.

**The person wins.** When a step is run again and you had changed its result file, your
file stays and stays in use; the new result is written beside it as `<name>.new.md` and
Needs you says so. `lake rules undo` removes the result files Lake wrote and leaves any
you changed.

`lake rules test` runs nothing outside Lake: for a step that would make something it
shows the result of the last real run, when there is one.

## Asking before a step sends

A step that reaches outside Lake can wait for your yes: `ask_first = true` on the action.
Every action says where it reaches. Lake's own actions (`tag.add`, `needs-you.add`, …)
stay inside Lake and never ask; `ask_first` on one is a mistake `lake rules check` names.
An action that runs a program (`script.run`, a plugin's) counts as reaching other people,
since Lake cannot know what the program does with what it is handed. An action of a
connection ([CONNECTIONS.md](CONNECTIONS.md)) says for itself whether it stays in your own
space in the service or can reach other people. A step whose connection is not set up, or
is over today's limit, stops like a failed step and Needs you says which.

- When the rule gets to such a step, Lake writes the exact values it would send to
  `runs/<rule id>/<step>-values.json` in the memory's folder, marks the step `waiting`
  and shows it in Needs you with those values. Nothing has been sent. `lake needs`
  lists it with the values and the two commands below.
- **Send** (`lake rules approve <memory> <rule>`) sends the values as they are on file
  then, so what you changed (Edit on the card, `--set "Name=value"`, or the file itself)
  is what goes. The rule then carries on with its next step.
- **Don't send** (`lake rules reject`) ends the rule for that memory. The step is
  `declined`, and what the steps above made is kept. `lake rules retry` is still there
  if you change your mind.
- **Don't ask again for this step** (`--stop-asking`) is kept in `lake.toml` under
  `[rules] ask_off` as `<rule id>/<step>`, never in your rule file. The app offers it
  already ticked for a step that only touches your own space and unticked for one that
  reaches others. `lake rules ask <rule> <step>` turns asking back on.
- A waiting step survives quitting: it is never sent by a restart or by `lake rules run`.
- Every step that reaches outside Lake in a rule with steps keeps that values file,
  asked or not, and Rule runs (`lake rules log --json`) lists the values per run and step.
  The event log never holds them.
- `lake rules test` sends nothing and waits for nothing: it shows the values that would go.

## Chains

What a rule does is itself an event: `tag.add`, `label.add` and `state.set` on a memory log
`memory.changed`, and `emit` logs the event it names. Rules waiting for those run next, and
so on. Every such event carries its `cause`, so anything in `lake events` traces back to
where it began.

```toml
[[rule]]
id = "list.start"
if = { text.any_of = ["start a list"] }
then = [{ action = "state.set", scope = "library", key = "mode", value = "listing" }]

[[rule]]
id = "list.item"
if = { library.mode.is = "listing" }
then = [{ action = "tag.add", tag = "list" }]
```

That is a state machine: `library.mode` is the state, each rule a transition.

## What you can rely on

1. **Once.** A rule acts on a memory once, ever. What it did is kept in the memory
   (`runs` in `memory.json`, under `rule:<id>/<n>` for its nth action), so reindexing,
   transcribing again, editing or restarting never makes it act twice. For an event about no
   memory, a rule acts once per chain.
2. **The person wins.** A label the person turned off stays off. A tag they removed is not
   put back, because the rule that added it has acted.
3. **One snapshot.** Every rule started by an event judges the memory as it was when the
   event was handled; none sees what another did until the next step of the chain. Then they
   act in order of priority, then id. The same events give the same result every time.
4. **Chains end.** A rule acts once, so rules that set each other off stop by themselves.
   A chain is also cut after 8 steps, with a `rule.loop` event saying where.
5. **A rule can add, never take away.** There is no action that removes a tag or a label,
   edits the words, or deletes anything. What a rule added, you can take back:
   `lake rules undo <memory> <rule>` removes exactly that, and the rule stays done with the
   memory.
6. **Events are handed out once.** If Lake stops in the middle of handling an event, that
   event's rules are not run again when it starts: nothing is done twice, and
   `lake rules test` shows what would have happened.
7. **Rules wait for Lake.** They hear a memory's events when Lake has finished with it, so a
   rule waiting for `memory.imported` already sees the labels. Rules you add apply to what
   happens from then on.
8. **Rules scale.** All phrases of all rules are searched for in one pass over the text,
   and a pattern is only run where a piece of text it needs was seen. 5,000 rules against an
   hour of speech take a fraction of a second (`tests/rules.rs` holds Lake to it).

## Not there yet

- The app lists rules and switches them; writing one is done in a file, and checking and
  testing with `lake rules check`, `test` and `explain`.
- No timers: a rule cannot wait or run later.
