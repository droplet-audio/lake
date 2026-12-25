# Agent rules for Lake

Binding for every coding agent here. Build steps: [docs/DEVELOPING.md](docs/DEVELOPING.md).
If a rule blocks the task, stop and say so. Do not work around it.

## 1. Before you write

- Read the code you will change and the document for it: `docs/ARCHITECTURE.md` first, then
  HOOKS, EVENTS, RULES, PLUGINS, ROUTER, SPEAKERS, AUDIO-PREP, UI-API, NETWORK or RELEASING.
- Make the smallest change that solves the problem. No drive-by refactors, no options nobody
  asked for.

## 2. Prove it works

- A behaviour change comes with a test that fails without it. A bug fix starts with the test
  that reproduces the bug.
- Before every push, both must pass: `just check` (fmt, clippy with warnings as errors, UI
  lint) and `just test` (all Rust tests, UI tests, UI build; on Linux it needs `xvfb`).
- Never get to green by weakening, skipping or deleting a test, silencing a lint, or
  swallowing an error.
- Say what you ran and what you could not run. Never describe untested code as working.

## 3. Invariants

- **Recordings are never lost or altered.** Source audio is never modified. Nothing is deleted
  from a Droplet before a verified copy exists.
- **Protection costs no feature.** What works in a plain library works in an unlocked
  protected one (`docs/VAULT.md`), with a test in both.
- **Files are the truth.** `lake.sqlite` is an index that `lake reindex` rebuilds.
- **Pipeline stages are idempotent** and mark themselves in `memory.json`.
- **Nothing leaves the computer unasked.** No network request that `docs/NETWORK.md` does not list.
- **The person wins.** A model, a hook or a re-run never overwrites their edits, labels or
  names.
- **Boundaries hold.** Engines sit behind the traits in `lake-core::engines`; backends live in
  `lake-ml`. The UI reaches the backend only through `docs/UI-API.md`, its text lives in
  `strings.ts`, and every action in the app has a `lake` CLI twin.
- **Public interfaces only grow.** The hook contract (`docs/HOOKS.md`), `memory.json` and the
  CLI are used by other people's scripts: add, do not rename or remove.
- **Dependencies, models and data are rare** and Apache-2.0 compatible. Name each new one's
  licence in the pull request.

## 4. Keep the record true

- Documents describe what exists. Update them in the same pull request and delete what
  stopped being true.
- A change a person using Lake would notice gets one plain sentence under Unreleased in
  `CHANGELOG.md`.
- Never commit recordings, transcripts, a library folder, keys or tokens.

## 5. Branches and pull requests

- Types: `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `ci`, `chore`.
- Branch: `<type>/<about five words, lowercase, hyphenated>`, for example
  `feat/add-speaker-diarization-low-latency`. No `claude/` prefix.
- Pull request title: `<type>: <what changes, imperative>`, for example
  `fix: keep stereo when a clip is re-imported`. It becomes the squashed commit on `main`.
- One purpose per pull request. Fill in the template.
- Never push to `main`, force-push a shared branch, or merge without the maintainer's word.

## 6. Ask first

Only on the maintainer's explicit request: changes under `.github/` or `scripts/release/`,
version bumps, tags, releases, anything touching signing keys, a new network request, or a
change to the library format that old libraries cannot read.
