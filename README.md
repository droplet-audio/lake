<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="128" height="128" alt="Lake icon: a moon over a dark lake, its reflection a sound wave">
</p>

<h1 align="center">Lake</h1>

<p align="center">
  <b>Your recordings, turned into memories you can search. Everything stays on your computer.</b>
</p>

<p align="center">
  <a href="https://github.com/droplet-audio/lake/releases/latest"><img src="https://img.shields.io/github/v/release/droplet-audio/lake?label=release&color=2f6feb" alt="Latest release"></a>
  <a href="https://github.com/droplet-audio/lake/actions/workflows/ci.yml"><img src="https://github.com/droplet-audio/lake/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="Platforms: macOS, Windows, Linux">
  <a href="https://github.com/droplet-audio/lake/releases"><img src="https://img.shields.io/github/downloads/droplet-audio/lake/total?color=success" alt="Downloads"></a>
  <a href="CONTRIBUTING.md"><img src="https://img.shields.io/badge/PRs-welcome-brightgreen" alt="Pull requests welcome"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="https://dropletaudio.com">dropletaudio.com</a>
</p>

<p align="center">
  <img src="docs/images/lake.png" width="860" alt="Lake's timeline with a conversation open: labels, speakers, a summary, action items and the transcript (sample data)">
</p>

Lake is the desktop app for [Droplet](https://dropletaudio.com), a wearable recorder. It also
works on its own: press Record or drop in audio files. Lake transcribes what was said, works
out who said it, labels it, and keeps it as plain files in a folder you own.

> [!NOTE]
> Lake is pre-alpha. It works and it updates itself, but things change quickly and some parts
> are simple for now: titles, summaries and action items come from rules, not a language model.

## What it does

- **Transcribes on your computer.** Record from the microphone or import wav, flac, mp3, m4a,
  ogg and opus files. Speech recognition is NVIDIA Parakeet, run locally with sherpa-onnx.
- **Labels every memory** as a Memory, Conversation, Reminder or Research, with a small local
  model that learns from your corrections ([docs/ROUTER.md](docs/ROUTER.md)).
- **Knows who is speaking.** Name a voice once and Lake recognises it in later recordings
  ([docs/SPEAKERS.md](docs/SPEAKERS.md)).
- **Syncs clips from a Droplet** and removes a clip from the device only after it is safely on
  your disk.
- **Search** across every transcript, and land on the moment something was said.
- **Plain files.** The library is a folder of audio, transcripts and Markdown notes that work
  with Obsidian or any editor. Hook scripts run when a memory is made
  ([docs/HOOKS.md](docs/HOOKS.md), [hooks/examples](hooks/examples)).
- **A command line** (`lake`) that does everything the app does.
- **Signed updates.** Lake installs an update only if it was signed with Lake's release key,
  and never restarts on its own.

## Privacy

Nothing leaves your computer unless you connect a service. A connection can only reach the
service it names and send what it lists, and Lake keeps a record of what went where. Plugins
and scripts you install yourself are programs that run with your rights. Lake does not fence
them yet, so install only what you would run yourself.

There is no account and no telemetry. Without a connection, Lake uses the network only to
download a speech model you asked for and to check for and download updates, which one switch
turns off. [docs/NETWORK.md](docs/NETWORK.md) lists every request Lake can make, and
[docs/CONNECTIONS.md](docs/CONNECTIONS.md) says what a connection may do.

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

## Repository layout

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

## Build from source

```sh
cargo build --release -p lake-cli          # the CLI
cd apps/desktop && pnpm install && pnpm tauri dev   # the desktop app (needs the Tauri prerequisites for your OS)
```

See [docs/DEVELOPING.md](docs/DEVELOPING.md).

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the crates, the pipeline and the library format as built.
- [docs/HOOKS.md](docs/HOOKS.md): hook scripts, their contract and how Lake enforces it.
- [AGENTS.md](AGENTS.md): the rules for coding agents working in this repository.
- [docs/RELEASING.md](docs/RELEASING.md): how a release is built, signed and published.
- [CHANGELOG.md](CHANGELOG.md): what changed in each version.

## Contributing

Issues and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) says how a change
gets in. To report a security problem, see [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE).
