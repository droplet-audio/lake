# Contributing to Lake

Thank you for looking. Lake is pre-alpha and moves quickly, so a short issue before a large
change saves you work: say what you want to change and why, and wait for a yes.

## How a change gets in

1. Fork the repository and make a branch named `<type>/<short-description>`, where the type is
   `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `ci` or `chore`. Changes reach `main`
   through pull requests titled `<type>: <what changes>`. Coding agents follow
   [AGENTS.md](AGENTS.md) as well.
2. Build and test as in [docs/DEVELOPING.md](docs/DEVELOPING.md). Before you push:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace        # on Linux: xvfb-run -a cargo test --workspace
   cd apps/desktop && pnpm install && pnpm lint && pnpm test && pnpm build
   ```
   With [just](https://github.com/casey/just), `just check` and `just test` run the same.
3. Add a line under `Unreleased` in [CHANGELOG.md](CHANGELOG.md) if a person using Lake would
   notice the change.
4. Open a pull request. CI does not start on a pull request from a fork until a maintainer
   has looked at it and approved the run.
5. A maintainer reviews it. A pull request merges, squashed into one commit, once a code
   owner has approved it, every review comment is resolved and CI is green. A push after an
   approval needs a new approval.

## What will be asked of a change

- **Nothing leaves the computer.** Lake makes no network request that
  [docs/NETWORK.md](docs/NETWORK.md) does not list. A change that adds one needs a strong
  reason and an entry there.
- **Dependencies are added sparingly.** Name the licence of a new one in the pull request. It
  has to be compatible with Apache-2.0, and so does any model or data set.
- **Workflows and release scripts** (`.github/`, `scripts/release/`) are changed by maintainers.
  A pull request that needs a change there should say so in an issue first. Actions are pinned
  to commit SHAs.
- **Tests** come with the change they cover.

## Licence

Lake is licensed under [Apache-2.0](LICENSE). By opening a pull request you agree that your
contribution is licensed under the same terms (section 5 of the licence), and you confirm that
you have the right to submit it.

## Security

Do not report a vulnerability in an issue or a pull request: see [SECURITY.md](SECURITY.md).
