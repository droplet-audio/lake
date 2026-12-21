# Network activity

Lake makes no network connection unless one of these happens. Nothing else is permitted;
a change to this list is a change to this file first.

| When | Host | What | Opt-in? |
|---|---|---|---|
| Model download (`lake models pull`, the app's download button) | `github.com` → `release-assets.githubusercontent.com` (sherpa-onnx release assets) | the model archives listed in `models/manifest.toml`, verified by SHA-256 (a model without a pinned checksum is refused). A download that breaks off continues from where it stopped (up to 5 tries); one that goes silent for 30 s counts as broken | yes: the user asks for each download |
| Update check, when the person turned checks on (Settings > Updates, or the first-launch question in builds that ask), at launch and daily; or Check now | the feed in `LAKE_UPDATE_URL` (default: this repository's `feed` release on `github.com`) | one GET of `stable.json` or `beta.json`; the URL carries Lake's version, OS, CPU type and installer kind, nothing else | yes |
| Update download, after a check found a newer version (or a signed rollback) | the host named in the feed (default: `github.com` release assets) | the installer for this OS, verified against the release key before it is kept | follows the check |
| Building from source | `github.com` (sherpa-onnx release assets) | the prebuilt speech-engine library, fetched by the `sherpa-onnx-sys` build script | developers only |

Not present: telemetry, crash reporting, any
cloud model, any integration that sends text elsewhere (Notion and Google Docs exporters are
planned as explicit opt-ins and will be listed here when they exist).
