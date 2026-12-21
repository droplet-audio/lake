# Lake

Lake is the desktop companion for [Droplet](https://github.com/droplet-audio/droplet-device), a
wearable recorder. It turns audio into **memories**: transcribed, sorted by what they are,
searchable, and written into your own notes. Everything runs on your computer. Nothing leaves it.

**State: pre-alpha, first vertical slice.** Press Record, or drop audio files in (wav, flac,
mp3, m4a, ogg, opus), and get memories: local transcription (NVIDIA Parakeet via sherpa-onnx), a label on every memory
(memory, conversation, reminder, research) from a local multilingual model that
learns from your corrections ([docs/ROUTER.md](docs/ROUTER.md)), a searchable library of plain files, Markdown notes for Obsidian
or any folder, hook scripts, and a CLI that does everything the app does. Direct sync from
the Droplet and firmware update follow once the hardware exists. Builds are unsigned for now;
titles and summaries are heuristics until the local language-model tier lands.

- [docs/PHASE0.md](docs/PHASE0.md): the research and the architecture this repository follows.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the crates, the pipeline and the library format as built.
- Licence: Apache-2.0.
- [CONTRIBUTING.md](CONTRIBUTING.md): how to propose a change. [SECURITY.md](SECURITY.md): how to report a vulnerability.

## Install

On a Mac, in Terminal:

```sh
bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/main/scripts/install-macos.sh) --auto-update --open-at-login --dock
```

It installs the newest Stable version into Applications (or replaces the copy that is there),
turns on automatic updates and "Open Lake at login", and keeps Lake in the Dock. Leave an
option out and that part is left alone; `--help` lists them. Windows and Linux installers are
on the [releases page](https://github.com/droplet-audio/lake/releases). Until Lake is signed
with an Apple Developer ID, a copy downloaded with a browser has to be allowed once in System
Settings > Privacy & Security; the line above avoids that ([docs/RELEASING.md](docs/RELEASING.md)).

## Layout

```
crates/lake-core    domain model, library on disk, SQLite index, pipeline, labels, hooks, export
crates/lake-audio   decoding any audio file to 16 kHz PCM, peaks, loudness
crates/lake-ml      engine traits and backends (speech recognition, VAD, the label router), model manager
crates/lake-cli     the `lake` command line
apps/desktop        the Tauri 2 desktop app (React + TypeScript UI)
models/             manifest of downloadable models (no weights in git)
hooks/examples      example scripts for the hooks directory
docs/               design documents
```

## Build

```sh
cargo build --release -p lake-cli          # the CLI
cd apps/desktop && pnpm install && pnpm tauri dev   # the desktop app (needs the Tauri prerequisites for your OS)
```

See [docs/DEVELOPING.md](docs/DEVELOPING.md).
