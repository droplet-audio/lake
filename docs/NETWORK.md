# Network activity

Lake makes no network connection unless one of these happens. Nothing else is permitted;
a change to this list is a change to this file first.

| When | Host | What | Opt-in? |
|---|---|---|---|
| Model download (`lake models pull`, the app's download button) | `github.com` → `release-assets.githubusercontent.com` (sherpa-onnx release assets) | the model archives listed in `models/manifest.toml`, verified by SHA-256 | yes: the user asks for each download |
| Building from source | `github.com` (sherpa-onnx release assets) | the prebuilt speech-engine library, fetched by the `sherpa-onnx-sys` build script | developers only |

Not present: telemetry, crash reporting, update checks (planned as an opt-in toggle), any
cloud model, any integration that sends text elsewhere (Notion and Google Docs exporters are
planned as explicit opt-ins and will be listed here when they exist).
