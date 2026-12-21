# Releasing Lake

How a version gets from `main` to people's computers, and how Lake updates itself.
The plan behind it: [How Lake ships and updates](https://claude.ai/artifact/A9jAZDEcRxqmFbXNRuVMki).

## The short version

```sh
# once
scripts/release/setup.sh                 # updater key, GitHub secrets and variables
scripts/release/setup-apple.sh …         # when the Apple Developer membership is approved

# every release
just release 0.3.0                       # version, changelog, tag, push -> draft release
#   install the draft on each OS (checklist below)
gh workflow run feed.yml -f action=publish -f version=0.3.0   # beta gets it
gh workflow run feed.yml -f action=promote -f version=0.3.0   # stable gets it, days later

# when something is wrong
gh workflow run feed.yml -f action=pull     -f version=0.3.0  # nobody new gets it
gh workflow run feed.yml -f action=rollback -f version=0.3.0  # and its users go back
```

## How it fits together

| Piece | What it does |
|---|---|
| `CHANGELOG.md` | Notes under **Unreleased** become the release notes and Lake's "What's new". |
| `just release X` (`scripts/release/release.sh`) | Sets the version in the workspace `Cargo.toml` (the only place it lives; `tauri.conf.json` has none), moves the notes, commits, tags `vX`, pushes. |
| `.github/workflows/release.yml` | On the tag: builds macOS (Apple silicon and Intel), Windows x64 (NSIS, per-user) and Linux x64 (AppImage, .deb, .rpm, on Ubuntu 22.04 so it runs there); signs every installer with the updater key; signs and notarizes macOS when Apple secrets exist; uploads to a **draft** release with `release.json` (this version's update manifest) and `SHA256SUMS.txt`. Verifies every signature with `minisign` against the public key before it is done. |
| `.github/workflows/feed.yml` | The only way the channels move: `publish`, `promote`, `pull`, `rollback`, `status`. Runs one at a time. |
| `scripts/release/feed.py` | The rules behind feed.yml, tested in `test_release.py`. |
| The `feed` release | Files Lake reads: `stable.json`, `beta.json`, plus `channels.json` (history) and `release-X.json` for each published version. |
| `apps/desktop/src-tauri/src/updates/` | The app side: when to check, what to accept, download, install. |

## What Lake does

- **Asking.** Builds made with `LAKE_UPDATE_CONSENT=opt-in` (the default) start with checks off;
  Settings > Updates turns them on. With `ask`, the first launch asks once, "Check
  automatically" being the default button. Developer builds (no key compiled in) never check.
- **Checking.** At launch (after 5 s) and once a day when checks are on; after a failed check,
  again an hour later. Check now works any time. The request is one GET of the channel file;
  its URL carries Lake's version, OS, CPU and installer kind, nothing else (`docs/NETWORK.md`).
- **Downloading.** In the background, at once. The file must carry a valid signature by the
  release key **and** that signature must name the version the feed announced
  (`requireSignedVersion`), so a feed cannot relabel an old build as new.
- **Installing.** Never on its own while Lake is open. When the download is verified a quiet
  "Restart to update" button appears beside the status pill; the update also installs
  whenever Lake quits. The button is disabled while Lake records, imports, transcribes or
  downloads a model (and the backend refuses too).
- **Per OS.** macOS replaces `Lake.app` (it must sit somewhere writable, normally
  Applications); Windows reruns the per-user NSIS installer with a progress bar and no
  questions; the Linux AppImage replaces itself; `.deb` and `.rpm` installs ask for the
  password through `pkexec`.
- **Channels.** Stable or Beta in Settings. Beta always serves the newest published version.
  Moving from Beta to Stable keeps your version until Stable passes it (no downgrade).

## Rollback, and why it is signed

The feed itself is not signed; only installers are. A tampered feed can therefore not install
anything Lake did not build, and cannot relabel builds, but it could offer an *older* genuine
build. So Lake installs an older version only when the channel file carries a **rollback
statement signed by the release key**: the channel, the version to go back to, the bad
versions it applies to, and an expiry (default 14 days). feed.yml's `rollback` writes and signs
it, then checks it with `minisign`; Lake checks it again before downloading.

| Situation | Do |
|---|---|
| Bad release, few have it | `pull`: the channel falls back to the version before; nobody new gets it. |
| Bad release, people have it, easy fix | Fix on `main`, `just release` the next patch, publish, promote. Everyone moves forward. |
| Bad release that hurts its users now | `rollback`: as `pull`, and copies on the bad version install the previous one. |
| A pulled version | Is never offered again, and cannot be published or promoted again. Ship a new number. |

## Before you publish: the 10-minute check

On a Mac, a Windows PC or VM, and a Linux VM, from the draft's files:

1. **Fresh install.** Install, open, record 5 seconds (macOS: the microphone prompt appears and
   the waveform moves; a silent take means the entitlement is missing), import a file.
2. **Update.** On a machine with the previous version, with checks on, publish to beta first
   if you like testing it for real, then: Check now, see "Restart to update", click it,
   confirm Settings shows the new version and your memories are still there.
3. **Quit path.** Same, but quit Lake instead of clicking Restart; the next launch is new.
4. macOS: `spctl -a -vv /Applications/Lake.app` says `accepted, source=Notarized Developer ID`.

`scripts/release/e2e-linux.sh` automates steps 2 and 3 for the Linux AppImage, plus the
refusals (no rollback, a relabelled build, a wrong signature); CI runs it on every change.

## Keys and where they live

| Key | Where | If lost | If leaked |
|---|---|---|---|
| Updater key (`tauri signer`) + password | GitHub secrets, `~/Lake-release-keys/`, login Keychain; also put both in your password manager | installed copies can never update again | with control of the feed, someone could push code to every copy: rotate (`setup.sh --rotate`) and ship a release telling people to reinstall |
| Apple Developer ID certificate (`.p12`) + password | GitHub secrets, password manager | make a new one; same Team ID, updates keep working | revoke it at developer.apple.com |
| App Store Connect API key (`.p8`) | GitHub secret, password manager | make a new one | revoke it in App Store Connect |

The public half of the updater key is the `LAKE_UPDATER_PUBKEY` variable and is compiled into
every build; release.yml refuses to finish if any installer does not verify against it.

## Apple signing (once membership is approved)

1. In Keychain Access on your Mac: Keychain Access > Certificate Assistant > Request a
   Certificate From a Certificate Authority; your email, "Saved to disk".
2. developer.apple.com > Certificates > **+** > **Developer ID Application** (not "Apple
   Distribution"); upload the request; download and double-click the certificate.
3. In Keychain Access, under My Certificates, right-click "Developer ID Application: …" >
   Export, as `.p12`, with a strong password.
4. App Store Connect > Users and Access > Integrations > App Store Connect API > **+**, role
   Developer. Download the `.p8` (only once) and copy the Issuer ID shown above the list.
5. `scripts/release/setup-apple.sh ~/Downloads/Certificates.p12 ~/Downloads/AuthKey_XXXXXXXXXX.p8 <issuer-id>`

The next release build signs with the Hardened Runtime, keeps the microphone entitlement
(`Entitlements.plist`, checked by the build) and notarizes. To sign a version already tagged,
`gh workflow run release.yml -f tag=vX` rebuilds it.

## Settings the builds read

| Variable | Default | Meaning |
|---|---|---|
| `LAKE_UPDATER_PUBKEY` | (set by setup.sh) | public key compiled into Lake |
| `LAKE_UPDATE_URL` | the `feed` release of this repository | the feed, with `{channel}`. Compiled into Lake, so changing host later needs one release that points at the new one. Anything that serves the two files works: a public repository, Cloudflare R2, a Worker route on dropletaudio.com |
| `LAKE_UPDATE_CONSENT` | `opt-in` | `opt-in` or `ask` (first-launch question) |
| `LAKE_DOWNLOAD_BASE` | this repository's releases | where the manifests say installers are, if a proxy serves them |
| `LAKE_RELEASE_ENVIRONMENT` | `release` when the plan allows it | the protected environment holding the secrets |

The repository is public, so its release files and the `feed` release are what every installed
Lake downloads, with no account. Moving the feed to another host (a dropletaudio.com route, R2)
later takes one `LAKE_UPDATE_URL` change and one release that carries the new URL.

## Sizes

Every build of `main` measures what a person downloads and what lands on disk,
per OS, with `scripts/release/sizes.py`: the table is in the run's summary and
each number is a check annotation, so it reads back through the GitHub API.
Windows is measured by installing the NSIS build silently on the runner.
