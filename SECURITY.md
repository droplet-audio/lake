# Security

Lake records and transcribes private audio, and it updates itself, so security reports are
taken seriously.

## Reporting a vulnerability

Please do not open a public issue. Report it privately on GitHub:
[Report a vulnerability](https://github.com/droplet-audio/lake/security/advisories/new)
(the Security tab of this repository, "Report a vulnerability").

It helps to say what you found, the version or commit, and how to reproduce it.

Lake is pre-alpha software maintained on a best-effort basis. It comes with no warranty and no
guaranteed response or fix time, as the [licence](LICENSE) says.

## How releases are protected

Installers are built without any secret and signed in a separate job that waits for a
maintainer's approval. Lake only installs an update whose signature matches the key compiled
into it. [docs/RELEASING.md](docs/RELEASING.md) describes the whole path.
