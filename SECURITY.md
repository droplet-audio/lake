# Security

Lake records and transcribes private audio, and it updates itself. A flaw in either matters.

## Reporting a vulnerability

Please do not open a public issue. Report it privately on GitHub:
[Report a vulnerability](https://github.com/droplet-audio/lake/security/advisories/new)
(the Security tab of this repository, "Report a vulnerability").

Say what you found, the version or commit, and how to reproduce it. You will get an answer
within a week. Once a fix is released, the advisory is published and credits you, unless you
would rather not be named.

## What is in scope

- Lake reading, writing or sending anything it should not (it is meant to make no network
  requests beyond the ones listed in [docs/NETWORK.md](docs/NETWORK.md)).
- The updater accepting an installer or a feed that the release key did not sign.
- The release pipeline (`.github/workflows`, `scripts/release`): anything that would let a
  pull request reach a secret or change what a release contains.
- The install script (`scripts/install-macos.sh`).

## Supported versions

The newest release on the Stable channel. Fixes are released as a new version; older versions
are not patched.

## How releases are protected

Installers are built without any secret and signed in a separate job that waits for a
maintainer's approval. Lake only installs an update whose signature matches the key compiled
into it. [docs/RELEASING.md](docs/RELEASING.md) describes the whole path.
