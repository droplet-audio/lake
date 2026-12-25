# Developing Lake

## Prerequisites

| Tool | Version | Notes |
|---|---|---|
| Rust | stable, 1.89 or newer | `rustup` |
| Node + pnpm | Node 22, pnpm 10 | the UI and the Tauri CLI |
| Tauri prerequisites | per OS | https://v2.tauri.app/start/prerequisites/ (Linux: `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf`; `xvfb` to run the tests) |
| C compiler, `perl`, `make` | Linux | the index's SQLite is SQLCipher (docs/VAULT.md), which there needs OpenSSL; it is built from source on the first build (a minute or two), nothing to install beyond these. A Mac uses the system's crypto |
| Perl, NASM | Windows | the same OpenSSL build. It needs a full Perl such as [Strawberry Perl](https://strawberryperl.com); the Perl that comes with Git for Windows lacks modules it uses, and `scripts/release/build.sh` picks a full one when it runs in Git Bash. In another shell, put it first on the path or name it in `OPENSSL_SRC_PERL`. [NASM](https://www.nasm.us) is optional: without it OpenSSL is built without its assembly code and a locked index is slower |
| `just` | optional | the recipes in `justfile` |

The speech engine (`sherpa-onnx`) downloads a prebuilt static library at build time from
GitHub releases. Behind a proxy that re-signs TLS, download the archive yourself and point the
build at it: `SHERPA_ONNX_ARCHIVE_DIR=/path/with/sherpa-onnx-v<ver>-<os>-<arch>-static-lib.tar.bz2`.

## Build and run

```sh
cargo build -p lake-cli                     # the CLI at target/debug/lake
cargo test --workspace                      # unit tests (no models needed); on Linux one opens a
                                            # webview, so: xvfb-run -a cargo test --workspace
cd apps/desktop && pnpm install && pnpm tauri dev   # the desktop app
cd apps/desktop && pnpm dev                 # the UI alone in a browser, against a mock backend
cd apps/desktop && pnpm test                # the UI's own tests (Node's test runner, no browser)
```

The app's program is called `Lake` on macOS and Windows (`mainBinaryName` in
`tauri.macos.conf.json` and `tauri.windows.conf.json`) and `lake-desktop` on Linux, where
`lake` is the command line. Cargo still builds `lake-desktop` everywhere and `tauri build`
renames it, so `pnpm tauri dev` runs under the name `lake-desktop`. On a Mac or on Windows,
where file names ignore case, a `tauri build` therefore replaces a CLI built into the same
folder (`target/release/lake`); `cargo build -p lake-cli` or `cargo run -p lake-cli` puts it
back. macOS builds are signed ad hoc (`"signingIdentity": "-"`) unless
`APPLE_SIGNING_IDENTITY` names a certificate.

Models are not in git. The first `lake import` (or the app's first run) asks for the speech
model; `lake models pull parakeet-tdt-0.6b-v3-int8` and `lake models pull silero-vad` fetch
them into `<library>/models/`. The library is `~/Lake` or `$LAKE_LIBRARY` or `--library DIR`.

Try it:

```sh
lake --library ./.lake-dev models pull silero-vad
lake --library ./.lake-dev models pull parakeet-tdt-0.6b-v3-int8
lake --library ./.lake-dev record --seconds 10            # from the microphone
lake --library ./.lake-dev import some-recording.m4a
lake --library ./.lake-dev list
lake --library ./.lake-dev show <id>
lake --library ./.lake-dev models pull multilingual-e5-base   # the sorting model
lake --library ./.lake-dev label <id> reminder on             # Lake learns from it
lake --library ./.lake-dev route --text "remind me to call Anna on Friday"
lake --library ./.lake-dev export --to ~/ObsidianVault
```

## Testing without the app

Every route through the desktop UI has a CLI twin, so the backend can be exercised
from a terminal (or by an agent) and the UI alone can be checked in a browser:

| In the app | From a terminal |
|---|---|
| Record / Stop | `lake record [--seconds N] [--device NAME] [--list-devices] [--no-import]` |
| Import…, drag and drop | `lake import FILE…` |
| Today, Timeline, labels | `lake list` (Today is the newest day) |
| Search | `lake search QUERY [--limit N] [--words-only] [--since DAY] [--until DAY]` (with `--json`: the moments, as the app gets them; `--words-only` skips the meaning model, which takes a second or two to load; `--since` and `--until` keep the search to memories recorded in that period: a day like `2026-12-01` on this computer's clock, the `--until` day included, or an RFC 3339 moment) |
| Settings > Search: see and forget kept searches, stop keeping them | `lake searches [--json]`, `lake searches clear`, `lake config set search.remember false` (only the app adds to them) |
| `#tag` in Search, a tag on a memory's page | `lake list --tag TAG` |
| Detail pane | `lake show ID`, `lake where ID` |
| Label toggles, Let Lake decide | `lake label ID LABEL on\|off\|auto` |
| Sort again (after a model download) | `lake route ID… \| --all` |
| Your clips and labels as a test set | `lake dataset FILE [--checked]` |
| Title edit | `lake title ID TEXT` |
| Tick a to-do | `lake done ID NUMBER\|TEXT [--undo]` |
| Delete (on a memory's page, by right click, or for several picked in the list) | `lake delete ID`, once per memory |
| Settings > Maintenance: deleted memories in the trash, Empty now | `lake trash [--json]`, `lake trash empty` |
| Label for several picked in the list | `lake label ID LABEL on\|off`, once per memory |
| Try again | `lake resume ID` |
| Settings | `lake config`, `lake config set KEY VALUE` (e.g. `export.enabled true`) |
| Export all now | `lake export [--to DIR]` |
| Rebuild index | `lake reindex` |
| Model download card | `lake models pull ID` |
| Status pill | `lake doctor` |
| Rules: the list, a rule's switch, Show folder | `lake rules`, `lake rules on <rule>`, `lake rules off <rule>` |
| Rule runs, What rules did, Undo | `lake rules log [<memory>]`, `lake rules undo <memory> <rule>` |
| Plugins list | `lake plugins` |
| Rules: New rule, Edit, Save rule, Delete rule | `lake rules save <file\|->`, `lake rules remove <rule>` |
| Settings: Add label, Remove | `lake labels add <name>`, `lake labels remove <id>`, `lake labels` |
| Needs you, Done | `lake needs`, `lake done <memory> "<text>"` |
| (no screen yet) lock a library with a key of its own, check it, make it plain again | `lake protect`, `lake protect --check`, `lake unprotect` (docs/VAULT.md) |
| (no screen yet) what happened, installed hooks, checking and testing rules | `lake events`, `lake hooks`, `lake rules check`, `test`, `explain`, `run` |

The UI itself runs against a browser mock with `pnpm dev`; the mock simulates imports,
model downloads and recording, so screenshots of every state can be taken headlessly:

```sh
cd apps/desktop && pnpm dev --port 1420 &
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless=new --window-size=1180,760 \
  --screenshot=ui.png http://localhost:1420/          # add ?model=missing for the download state
```

The recorder needs a microphone: on macOS the app bundle declares
`NSMicrophoneUsageDescription` (`apps/desktop/src-tauri/Info.plist`) and the system asks once;
a bare dev binary inherits the permission of the terminal that launched it.

Whether a search finds a moment again, and the detail said in it, is measured on real
recordings through `lake import` and `lake search`: `scripts/recall-bench/bench.sh`
([RECALL.md](RECALL.md)). It runs any build, so a change to search or to transcription can be
compared before and after.

## Layout and rules

- Files are the truth: a memory is a directory with `source.<ext>`, `peaks.json`,
  `transcript.json`, `memory.json`, `memory.md`. `lake.sqlite` is an index that
  `lake reindex` rebuilds. Never write anything the index cannot be rebuilt from. The one
  thing in that file that is not rebuilt is the event log (docs/EVENTS.md), and nothing may
  depend on it surviving.
- Every pipeline stage is idempotent and marks itself in `memory.json`; `lake resume <id>`
  or the app's worker re-runs what is missing.
- Engines are behind traits in `lake-core::engines`; add a backend in `lake-ml`, never a
  dependency on a backend in `lake-core`.
- No network calls except model downloads from the manifest and integrations the user turns
  on. Keep it that way; list any new host in `docs/NETWORK.md`.
- User-facing strings in the UI live in `apps/desktop/src/strings.ts`.
- A protected library (docs/VAULT.md) does what a plain one does. Protection is a choice
  about privacy, not a smaller Lake: build and test each feature in both, read and write a
  library's files only through `lake_core::library`, and list in docs/VAULT.md what cannot
  work there yet.
- Hook scripts follow the contract in [HOOKS.md](HOOKS.md); a change to it changes the doc and
  `crates/lake-core/tests/hooks.rs` with it.
- Commit at green checkpoints; `just check` before pushing (fmt, clippy, lint).

## Buttons in the app

- A button that starts something (New rule, Show folder, Delete, Send, Save) carries an icon
  before its name when a plain picture of the action exists. Answers to a question (Yes, No,
  Cancel, Not now, Next, Done, Close) and switches of a view (See details, Open) stay text
  only. Reuse the icon the same action already has elsewhere: a bin for delete, forget and
  remove, a folder for show and choose, a pencil for edit and rename, a circular arrow for
  try again, check and rebuild, a tick for save and done.
- Icons come from `apps/desktop/src/components/Icons.tsx`: 16-unit view box, 1.5 stroke,
  the drawing centred on y = 8. Put the icon as the first child of the `.btn`, then the text.
- Two sizes. `btn btn--small` (24 px) everywhere inside a page, panel, row or card. Plain
  `btn` (28 px) only for the one main action of a page, an empty screen, a dialog's footer
  or a full-screen step. Buttons that sit side by side are the same size.
- `.btn` centres the capital letters and the icon in the button in any font (see the comment
  on `.btn` in `app.css`). Do not give a `.btn` its own `height`, `line-height`, `gap`,
  `align-items` or `::before`; set `--btn-h`, `--btn-gap` or, on an icon of another size,
  `--icon`. A row with plain text beside buttons uses `align-items: baseline`.

## Releases

CI (`.github/workflows/ci.yml`) builds and tests on Linux, macOS and Windows and builds the
installers for all three the way a release does (`scripts/release/build.sh`), as workflow
artifacts; those copies never check for updates. Releases (the Cut release workflow, or `just release patch`),
signing, the update feed and rollbacks are in [RELEASING.md](RELEASING.md).

CI runs only the jobs a change can affect. `scripts/ci/changes.py` decides: a change to words
alone (README, `docs/`) runs none of them; a change inside a crate runs the Rust job, plus the
installers when the app depends on that crate (read from `cargo metadata`, not from a list);
the update test runs for the app's own code, its interface and the scripts it starts. A release
script that only cuts or publishes a release (`release.sh`, the setup scripts, the workflows
other than `ci.yml`) runs the Release scripts job alone. A path no
rule knows runs everything. To see what a change would run:
`python3 scripts/ci/changes.py --base origin/main`. A new top-level folder needs a rule there,
with a case in `scripts/ci/test_changes.py`.

Pull requests and `main` are checked on Linux and Windows only. The macOS jobs (the Rust
tests and the installer check) run when CI is started by hand, on any branch: Actions > CI >
Run workflow, or `gh workflow run ci.yml --ref <branch>`; such a run holds the macOS jobs and
nothing else. Do that for a change that touches code only a Mac runs: a release builds for
the Mac but runs no tests there.

GitHub's macOS runners run short some days. A job that waits 15 minutes for one is cancelled
("The job was not acquired by Runner of type hosted even after multiple attempts") and the run
is red although nothing was tested. `.github/workflows/retry-ci.yml` starts such a run's failed
jobs again, up to four tries in all, and says so in its own run's summary.
`scripts/ci/starved.py` decides (tests: `scripts/ci/test_starved.py`): only jobs that never had
a machine count, a run in which a job ran and failed is left red, and so is a run whose branch
has a newer one or whose pull request is merged or closed. After the fourth try, use **Re-run failed jobs** on the run.

Developer builds cannot update themselves: the updater's key and feed are compiled in only by
the release workflow. To try the updater locally, `scripts/release/e2e-linux.sh` builds two
signed AppImages and updates one to the other.
