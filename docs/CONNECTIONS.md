# Connections

A connection lets rules use one outside service with a key the person gave Lake. It is the
only way anything made from a recording leaves the computer, and it is off until the person
sets it up.

Each connection is compiled into Lake behind one trait
(`lake-core::connections::Connection`). This version has the machinery and no connection yet:
the first ones arrive with their own entries in [NETWORK.md](NETWORK.md).

## What a connection says about itself

A fixed declaration, shown as it is on the first setup screen, by `lake connect` and in
[NETWORK.md](NETWORK.md) (a test holds that table to the code):

| Field | Meaning |
|---|---|
| `hosts` | The only hosts it may reach |
| `sends` | What goes there |
| `never` | What never does |
| `costs` | Who bills what |
| `keeps` | What the service does with what it gets |
| `caps` | Daily limits, each with a default the person can change |

It also lists its setup screens (paste a key; choose from a list the service returns) and its
actions. An action says whether what it sends can reach other people (`inside`, `own`,
`others`: see "Asking before a step sends" in [RULES.md](RULES.md)), whether it makes a
result a rule can name with `into`, and whether doing it twice is harmless.

## What you can rely on

1. **Off until set up.** Nothing is sent before the person finishes setup, and a key is kept
   only after the service accepted it in a check that sends none of their text.
2. **The key is in the system keychain and nowhere else**: Keychain on macOS, Credential
   Manager on Windows, the Secret Service on Linux. Never in `lake.toml`, the library, a log,
   an event or an error. No plugin, script or hook is ever handed a key. The keychain entry
   names the library folder, so a second library has its own key.
3. **Only declared hosts, only over https.** Lake makes every call itself and refuses a
   request to any other host before it leaves (`connections::http::Guard`); the refusal is
   logged. Redirects are not followed.
4. **Text only.** No connection may send audio or voiceprints.
5. **Every call is on the record.** One `connector.called` event per call ([EVENTS.md](EVENTS.md)):
   the connection, the action, the rule, the host, how many bytes went out and how it ended.
   Never the content.
6. **Daily caps.** A call past today's cap is not made. The step stops, Needs you says so, and
   it can be retried after the cap is raised or the next day (this computer's midnight).
7. **A step never fails silently.** A connection that is off, has no key, or whose key the
   service turns down stops the step with a card in Needs you that leads to Settings >
   Connections; Retry runs it from that step.
8. **Trying a rule on paper sends nothing** (`lake rules test`).

## Setting one up

In the app: Settings > Connections > Set up. Three screens: what it may do, the key (checked
before it is kept, then what the service lets you choose), the daily limits.

```sh
lake connect                       # every connection, how it is set up, today's use
lake connect <id>                  # set up: the key is read from the prompt (not shown) or from standard input
lake connect <id> --set model=...  # change a choice, keeping the key
lake connect test <id>             # check the kept key
lake connect cap <id> <name> <n>   # at most n a day
lake connect off <id>              # off; the key stays in the keychain
lake connect forget <id>           # off, key deleted
```

A key is never taken as an argument, so it does not end up in the shell's history.

What is kept in `lake.toml`:

```toml
[connections.example]
on = true
model = "example-large"   # what setup chose

[connections.example.caps]
calls = 50                # only caps changed from their default
```

## Not there yet

- No connection ships in this version.
- Plugins cannot use a connection yet (`uses` in a manifest and `lake connect call`).
- On Windows `lake connect <id>` shows the key while it is typed; pipe it in instead.
- Connections made by other people (a manifest format) wait until there are more than a few.
