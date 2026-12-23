# Network activity

Lake makes no network connection unless one of these happens. Your recordings, transcripts
and everything made from them never leave this computer in any of them. Nothing else is permitted;
a change to this list is a change to this file first.

| When | Host | What | Opt-in? |
|---|---|---|---|
| Model download (`lake models pull`, the app's download button) | `github.com` → `release-assets.githubusercontent.com` (sherpa-onnx release assets) | the model archives listed in `models/manifest.toml`, verified by SHA-256 (a model without a pinned checksum is refused). A download that breaks off continues from where it stopped (up to 5 tries); one that goes silent for 30 s counts as broken | yes: the user asks for each download |
| Update check, each time Lake opens and daily while it stays open, unless the person turned checks off (Settings > Updates; builds made with `LAKE_UPDATE_CONSENT=opt-in` or `ask` start with them off); or Check now | the feed in `LAKE_UPDATE_URL` (default: this repository's `feed` release on `github.com`) | one GET of `stable.json` or `beta.json`; the URL carries Lake's version, OS, CPU type and installer kind, nothing else | on by default, one switch turns it off |
| Update download, after a check found a newer version (or a signed rollback) | the host named in the feed (default: `github.com` release assets) | the installer for this OS, verified against the release key before it is kept | follows the check |
| Building from source | `github.com` (sherpa-onnx release assets) | the prebuilt speech-engine library, fetched by the `sherpa-onnx-sys` build script | developers only |
| Running the recall benchmark (`scripts/recall-bench/bench.sh`, docs/RECALL.md) | `huggingface.co` and the download hosts it redirects to; `pypi.org` → `files.pythonhosted.org` | downloads three public sets of recordings with their transcripts (12 GB) into a cache folder, and two Python packages that read them when they are missing; Lake's models come by `lake models pull` as in the first row. Nothing is sent | developers only: the script is not part of Lake and nothing starts it for you |

Not present: telemetry, crash reporting, any
cloud model, any integration that sends text elsewhere (Notion and Google Docs exporters are
planned as explicit opt-ins and will be listed here when they exist).
