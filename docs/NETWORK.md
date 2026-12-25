# Network activity

Lake makes no network connection unless one of these happens. Your recordings, transcripts
and everything made from them never leave this computer in any of them, except through a
connection you set up yourself (below). Nothing else is permitted; a change to this list is a
change to this file first.

| When | Host | What | Opt-in? |
|---|---|---|---|
| Model download (`lake models pull`, the app's download button) | `github.com` → `release-assets.githubusercontent.com` (release assets of sherpa-onnx, of `droplet-audio/multilingual-e5-8bit-embedding` for the sorting and search model, and of `droplet-audio/tinysummary` for the title model) | the models listed in `models/manifest.toml`, verified by SHA-256 (a model without a pinned checksum is refused). A download that breaks off continues from where it stopped (up to 5 tries); one that goes silent for 30 s counts as broken | yes: the user asks for each download |
| Update check, each time Lake opens and daily while it stays open, unless the person turned checks off (Settings > Updates; builds made with `LAKE_UPDATE_CONSENT=opt-in` or `ask` start with them off); or Check now | the feed in `LAKE_UPDATE_URL` (default: this repository's `feed` release on `github.com`) | one GET of `stable.json` or `beta.json`; the URL carries Lake's version, OS, CPU type and installer kind, nothing else | on by default, one switch turns it off |
| Update download, after a check found a newer version (or a signed rollback) | the host named in the feed (default: `github.com` release assets) | the installer for this OS, verified against the release key before it is kept | follows the check |
| Playing a memory, on Linux only | `127.0.0.1`: Lake's own server, reachable from this computer only | the app's window asks Lake for the audio it plays, because the Linux webview's player takes audio no other way. Nothing leaves the computer: the window uses no proxy. The server answers only a request that carries a secret made each time Lake starts, and only with a file in the library, one of the player's copies, or a recording of an unlocked protected library (docs/UI-API.md) | no: it is how audio plays on Linux |
| Building from source | `github.com` (sherpa-onnx release assets) | the prebuilt speech-engine library, fetched by the `sherpa-onnx-sys` build script | developers only |
| Running the recall benchmark (`scripts/recall-bench/bench.sh`, docs/RECALL.md) | `huggingface.co` and the download hosts it redirects to; `pypi.org` → `files.pythonhosted.org` | downloads three public sets of recordings with their transcripts (12 GB) into a cache folder, and two Python packages that read them when they are missing; Lake's models come by `lake models pull` as in the first row. Nothing is sent | developers only: the script is not part of Lake and nothing starts it for you |

## Connections the person sets up

Nothing leaves your computer unless you connect a service. A connection can only reach the
service it names and send what it lists, and Lake keeps a record of what went where
([CONNECTIONS.md](CONNECTIONS.md)). Each is off until you set it up with your own key, sends
text only, never audio or voiceprints, and is held to its row here by Lake itself: a request
to any other host is refused before it leaves.

Plugins and scripts you install yourself are programs that run with your rights. Lake does not
fence them yet, so install only what you would run yourself ([PLUGINS.md](PLUGINS.md),
[HOOKS.md](HOOKS.md)).

| Connection | Hosts | What is sent | Never sent | Opt-in? |
|---|---|---|---|---|
| Claude (`anthropic`) | `api.anthropic.com` | The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names. When a step leaves fields for Claude to fill: the result they are filled from, and the names of those fields and of their options | Audio, voices, other memories, file paths, or your name unless it is in those words | yes: off until the person sets it up with their own key; `lake connect off anthropic` turns it off |
| ChatGPT (`openai`) | `api.openai.com` | The words of the one memory a rule picked, the rule's prompt, your About me note if the prompt uses it, and any earlier result the prompt names. When a step leaves fields for ChatGPT to fill: the result they are filled from, and the names of those fields and of their options | Audio, voices, other memories, file paths, or your name unless it is in those words | yes: off until the person sets it up with their own key; `lake connect off openai` turns it off |

The table is written from each connection's declaration in `lake-core::connections`, and a
test fails when the two differ. Setting Claude or ChatGPT up, and `lake connect test anthropic` or `openai`, send one
request that lists the models the key can use and none of your text. Anthropic keeps requests
for up to 30 days. OpenAI keeps them for up to 30 days to watch for abuse; Lake asks it not
to store them as conversations.

Not present: telemetry, crash reporting, any cloud model or integration that is not a
connection listed above.
