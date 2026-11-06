# Developing Lake

## Prerequisites

| Tool | Version | Notes |
|---|---|---|
| Rust | stable, 1.89 or newer | `rustup` |
| Node + pnpm | Node 22, pnpm 10 | the UI and the Tauri CLI |
| Tauri prerequisites | per OS | https://v2.tauri.app/start/prerequisites/ (Linux: `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf`) |
| `just` | optional | the recipes in `justfile` |

The speech engine (`sherpa-onnx`) downloads a prebuilt static library at build time from
GitHub releases. Behind a proxy that re-signs TLS, download the archive yourself and point the
build at it: `SHERPA_ONNX_ARCHIVE_DIR=/path/with/sherpa-onnx-v<ver>-<os>-<arch>-static-lib.tar.bz2`.

## Build and run

```sh
cargo build -p lake-cli                     # the CLI at target/debug/lake
cargo test --workspace                      # unit tests (no models needed)
cd apps/desktop && pnpm install && pnpm tauri dev   # the desktop app
cd apps/desktop && pnpm dev                 # the UI alone in a browser, against a mock backend
```

Models are not in git. The first `lake import` (or the app's first run) asks for the speech
model; `lake models pull parakeet-tdt-0.6b-v3-int8` and `lake models pull silero-vad` fetch
them into `<library>/models/`. The library is `~/Lake` or `$LAKE_LIBRARY` or `--library DIR`.

Try it:

```sh
lake --library ./.lake-dev models pull silero-vad
lake --library ./.lake-dev models pull parakeet-tdt-0.6b-v3-int8
lake --library ./.lake-dev import some-recording.m4a
lake --library ./.lake-dev list
lake --library ./.lake-dev show <id>
lake --library ./.lake-dev category <id> "Note to self"    # Lake learns from it
lake --library ./.lake-dev export --to ~/ObsidianVault
```

## Layout and rules

- Files are the truth: a memory is a directory with `source.<ext>`, `peaks.json`,
  `transcript.json`, `memory.json`, `memory.md`. `lake.sqlite` is an index that
  `lake reindex` rebuilds. Never write anything the index cannot be rebuilt from.
- Every pipeline stage is idempotent and marks itself in `memory.json`; `lake resume <id>`
  or the app's worker re-runs what is missing.
- Engines are behind traits in `lake-core::engines`; add a backend in `lake-ml`, never a
  dependency on a backend in `lake-core`.
- No network calls except model downloads from the manifest and integrations the user turns
  on. Keep it that way; list any new host in `docs/NETWORK.md`.
- User-facing strings in the UI live in `apps/desktop/src/strings.ts`.
- Commit at green checkpoints; `just check` before pushing (fmt, clippy, lint).

## Releases

CI (`.github/workflows/ci.yml`) builds and tests on Linux, macOS and Windows and, on pushes
to `main`, produces unsigned installers as workflow artifacts. Signing and notarization are
added later (docs/PHASE0.md §5.12).
