# Releasing Lake

How a version gets from `main` to people's computers, and how Lake updates itself.
The plan behind it: [How Lake ships and updates](https://claude.ai/artifact/A9jAZDEcRxqmFbXNRuVMki).

## The short version

```sh
# once
scripts/release/setup.sh                 # updater key, the "release" environment, variables
scripts/release/setup-cut-release.sh     # lets the Cut release workflow push the release commit and tag
scripts/release/setup-apple.sh …         # when the Apple Developer membership is approved

# every release: Actions > Cut release > Run workflow, or
just release patch                       # 0.1.2 -> 0.1.3, built, signed, published, on Stable
#   approve the signing job when GitHub asks, a minute in; the rest runs by itself

# a release you want to try before everyone gets it
just release minor beta                  # the same, but only Beta gets it
gh workflow run feed.yml -f action=promote -f version=0.3.0   # stable gets it, when you say

# when something is wrong
gh workflow run feed.yml -f action=pull     -f version=0.3.0  # nobody new gets it
gh workflow run feed.yml -f action=rollback -f version=0.3.0  # and its users go back
```

## How it fits together

| Piece | What it does |
|---|---|
| `CHANGELOG.md` | Notes under **Unreleased** become the release notes and Lake's "What's new". |
| `.github/workflows/cut-release.yml` | The whole release, from one button (below). Sets the version in the workspace `Cargo.toml` (the only place it lives; `tauri.conf.json` has none), moves the notes, commits, tags `vX`, pushes commit and tag to `main` together, then calls `release.yml` and `feed.yml`. |
| `just release patch` (`scripts/release/release.sh`) | Presses that button from a terminal: `patch`, `minor`, `major` or an exact version, then `stable` (the default) or `beta`. Nothing in your clone changes. |
| `.github/workflows/retry-release.yml` | The last resort when GitHub had no machine for a build (macOS runners run short some days; a job that waits 15 minutes for one is cancelled). `release.yml` builds such a build again inside the run, up to four tries in all. Only if the fourth try gets no machine either has the run failed, and this starts its failed jobs again: at most three times, never for a build that really failed, and the sign job then asks for its approval again. |
| `.github/workflows/release.yml` | Called by `cut-release.yml` with the tag (which must be a version, on `main`); a pushed tag alone starts nothing. **Builds** macOS (Apple silicon and Intel), Windows x64 (NSIS, per-user) and Linux x64 (AppImage, .deb, .rpm, on Ubuntu 22.04 so it runs there) with `build.sh`, without the updater key; signs and notarizes macOS when Apple secrets exist. Then a separate **sign** job, which builds nothing, signs every installer with the updater key (`sign.py`), verifies each signature with `minisign` against the public key, and uploads to a **draft** release with `release.json` (this version's update manifest) and `SHA256SUMS.txt`. A published release is never rebuilt. |
| `.github/workflows/feed.yml` | The only way the channels move: `publish`, `promote`, `pull`, `rollback`, `status`. Runs one at a time. `publish` downloads the draft and checks its checksums, signatures and manifest again before anyone can download it. Running an action twice changes nothing the second time. |
| `scripts/release/feed.py`, `sign.py`, `build.sh`, `feed-sync.sh` | The rules behind the workflows, tested in `test_release.py` (which also runs `setup.sh` against a stand-in GitHub and checks the workflows' own rules: every action pinned to a commit, the key only in jobs that build nothing). |
| The `feed` release | Files Lake reads: `stable.json`, `beta.json`, plus `channels.json` (history) and `release-X.json` for each published version. |
| `apps/desktop/src-tauri/src/updates/` | The app side: when to check, what to accept, download, install. |

## Cutting a release

Actions > **Cut release** > Run workflow. Leave the branch on `main`: a release is what is on
`main`, and any other branch is refused. Pick `patch`, `minor` or `major` (or type an exact
version), and `stable` or `beta`.

| Job | What happens | Waits for you |
|---|---|---|
| Version and notes | Works out the version, moves the **Unreleased** notes under it and shows them in the run's summary. Stops here, with nothing pushed, when Unreleased is empty or the version exists. | |
| Commit and tag on main | Pushes the release commit (`chore: release X`) and the tag `vX`, both or neither. Stops if `main` moved meanwhile: run it again. | |
| Build and sign | `release.yml`: four builds, and the sign job, which GitHub asks you to approve as the builds start. Approve then or later: it signs only once all four builds have succeeded (`wait-for-builds.sh`, which waits up to five hours for them). A build that got no machine is built again, up to four tries in all (**Build again**, then **Build, try 3** and **Build, try 4**), while the approved sign job waits, so you are asked once; each try without a machine stays in the run as a cancelled job, and the run can end red although the release is out (the last job, **The channel serves it**, is the one that says). | **Approve the sign job**, any time from the first minute. |
| Publish | Starts when the sign job has succeeded, whatever became of a build's first try (`signed.sh` asks GitHub for the sign job). `feed.yml publish`: the draft is checked again and becomes public; Beta gets it. | |
| Promote | `feed.yml promote`: Stable gets it. Skipped for `beta`. | |
| The channel serves it | Asks the feed the way Lake does and fails unless it answers with the new version. | |

A job that fails can be run again from the run's page (Re-run failed jobs): the commit and tag
are not made twice, a draft's files are replaced, and feed actions change nothing the second
time. With `stable` nobody tries the build before everyone gets it; for a release that needs
the check below, cut it for `beta`, try it, then promote.

**How a workflow gets to push to `main`.** `main` takes changes only through reviewed pull
requests, and release tags only from admins; a workflow's own token is neither, and a tag it
pushed would start no build. So `setup-cut-release.sh` makes a deploy key for this repository,
puts "Deploy keys" on the bypass list of those two rulesets, and stores the key as a secret of
the `cut-release` environment, which only `main` may use. Only the job that pushes names that
environment. It runs git and nothing from the repository, and it refuses a commit that touches
anything but `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md` (`test_release.py` runs both jobs'
scripts against a repository of its own, and fails if another job ever names the key).
No one needs to approve that job: starting the workflow already takes write access, and the
signing approval still stands between a build and anyone's computer.

`cut-release.yml` calls `release.yml` with `secrets: inherit`. GitHub gives a called workflow
an empty string for any secret its caller does not pass, the secrets of an environment
included, and says nothing; which job reads which secret is still decided by the environment
each job of `release.yml` names.

## What Lake does

- **Asking.** Released builds check for updates unless the person turns that off in
  Settings > Updates (`LAKE_UPDATE_CONSENT=on`, the default). With `opt-in`, checks start off
  and the same switch turns them on. With `ask`, the first launch asks once, "Check
  automatically" being the default button. Developer builds (no key compiled in) never check.
- **Checking.** Every time Lake opens (after 5 s, unless it checked in the last ten minutes)
  and once a day while it stays open, when checks are on; after a failed check,
  again an hour later. Check now works any time: it says which version is out and downloads
  it only when the person presses Install update. The request is one GET of the channel file;
  its URL carries Lake's version, OS, CPU and installer kind, nothing else (`docs/NETWORK.md`).
- **Downloading.** In the background, at once. The file must carry a valid signature by the
  release key **and** that signature must name the version the feed announced
  (`requireSignedVersion`), so a feed cannot relabel an old build as new. There is no limit on
  how long a download may take, so it finishes on a slow connection; it is given up when
  nothing arrives for 30 seconds, or when the file passes 512 MB. A file that fails its
  signature is tried again a day later, not every hour.
- **Telling.** When a check finds a version, a pop-up says "An update is available" with
  Close and Update, on every page but Settings (which shows updates itself) and never while
  Lake records, imports or downloads a model; it opens when that ends. Update turns Close
  off, shows the download's progress, and restarts Lake into the new version when the file is
  verified. If Lake has started recording or importing by then, the pop-up says so, Close
  comes back, and Lake restarts when the work ends if the pop-up is still open. A failed
  download says why and offers Try again. Close keeps the quiet path below, and the same
  version is not offered again until Lake reopens.
- **Installing.** Never on its own while Lake is open: only after Update in the pop-up, or
  from the quiet "Restart to update" button that appears beside the status pill when the
  download is verified. The update also installs whenever Lake quits, where that needs no password. Where it would (a `.deb` or `.rpm`
  install, or a `Lake.app` in a folder you cannot write to), quitting just quits and the
  button stays for next time: a password prompt from an app that is closing is nobody's idea
  of quiet. The button is disabled while Lake records, imports, transcribes, downloads a
  model or syncs a Droplet (and the backend refuses too). Clicking it twice is one install.
- **Per OS.** macOS replaces `Lake.app` (it must sit somewhere writable, normally
  Applications); Windows reruns the per-user NSIS installer with a progress bar and no
  questions; the Linux AppImage replaces itself; `.deb` and `.rpm` installs ask for the
  password through `pkexec`.
- **Channels.** Stable or Beta in Settings. Beta always serves the newest published version.
  Moving from Beta to Stable keeps your version until Stable passes it (no downgrade).

## Installing on a Mac

```sh
bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/main/scripts/install-macos.sh) --auto-update --open-at-login --dock
```

`scripts/install-macos.sh` reads the channel file Lake itself reads (`--channel beta` for
Beta), downloads the app it names, checks it against the release's `SHA256SUMS.txt`, and puts
`Lake.app` in Applications. A copy that is there is replaced only when the new one is whole,
and never by an older version; a running Lake is never replaced. The three options set what
Lake's own switches set (Settings > Updates, Settings > General) and add the Dock icon. It
can be run again at any time. `test_release.py` runs it against a feed written by `feed.py`;
on macOS CI runs it with the app that was just built, opens that app and checks its name,
signature and login entry (`scripts/release/e2e-macos.sh`).

"Open Lake at login" is a launch agent (`~/Library/LaunchAgents/audio.droplet.lake.plist`),
not `SMAppService`: it works for a copy without a Developer ID signature. Lake rewrites the
entry at every launch, so it points at the copy that is running.

### Until Apple signing is set up

Mac builds are signed ad hoc: a valid signature that names no developer. What that means:

- **Opening.** The script above and Lake's own updates download without the quarantine mark
  browsers set, so Lake opens like any app. A `.dmg` downloaded with a browser is stopped by
  Gatekeeper the first time: System Settings > Privacy & Security > Open Anyway.
- **Updating.** Not affected. An update is trusted because it carries the release key's
  signature, which Lake checks itself; Apple's signature plays no part in it.
- **Permissions.** macOS ties the microphone permission to the developer who signed the app.
  An ad hoc signature names none, so every update is a new app to macOS and it asks for the
  microphone again. If a recording stays silent after an update, run
  `tccutil reset Microphone audio.droplet.lake` and open Lake again.

All three go away with the first release built after `setup-apple.sh`.

## Rollback, and why it is signed

The feed itself is not signed; only installers are. A tampered feed can therefore not install
anything Lake did not build, and cannot relabel builds, but it could offer an *older* genuine
build. So Lake installs an older version only when the channel file carries a **rollback
statement signed by the release key**: the channel, the version to go back to, the bad
versions it applies to, and an expiry (default 14 days, at most 30). feed.yml's `rollback`
writes and signs it, then checks it with `minisign`; Lake checks it again before downloading.
Rolling back a second bad version in a row carries the first one's users along.

| Situation | Do |
|---|---|
| Bad release, few have it | `pull`: the channel falls back to the version before; nobody new gets it. |
| Bad release, people have it, easy fix | Fix on `main`, `just release patch`. Everyone moves forward. |
| Bad release that hurts its users now | `rollback`: as `pull`, and copies on the bad version install the previous one. |
| A pulled version | Is never offered again, and cannot be published or promoted again. Ship a new number. |

## Before everyone gets it: the 10-minute check

For a release cut for `beta`, before you promote it. On a Mac, a Windows PC or VM, and a
Linux VM, from the release's files:

1. **Fresh install.** Install, open, record 5 seconds (macOS: the microphone prompt appears and
   the waveform moves; a silent take means the entitlement is missing), import a file.
2. **Update.** On a machine with the previous version, on the Beta channel with checks on:
   open Lake and wait for the "An update is available" pop-up, press Update, watch the bar,
   and after the restart confirm Settings shows the new version and your memories are still
   there.
3. **Quit path.** Same, but quit Lake instead of clicking Restart; the next launch is new.
4. macOS, once Apple signing is set up: `spctl -a -vv /Applications/Lake.app` says
   `accepted, source=Notarized Developer ID`. Before that: `codesign --verify --deep --strict
   /Applications/Lake.app` says nothing (the ad hoc signature holds).

`scripts/release/e2e-linux.sh` automates steps 2 and 3 for the Linux AppImage, built and
signed by the release's own scripts, plus the refusals (no rollback, a relabelled build, a
wrong signature, a file signed by a key Lake was not built to trust), a slow download that
must finish and a stalled one that must be given up; CI runs it on every change. CI also
builds the installers for all three systems with `build.sh` and runs the signing steps with
a key made for that run, so a release is never the first time those steps run.

## Keys and where they live

| Key | Where | If lost | If leaked |
|---|---|---|---|
| Updater key (`tauri signer`) + password | the `release` environment on GitHub, `~/Lake-release-keys/`, login Keychain; also put the three files in your password manager | installed copies can never update again | with control of the feed, someone could push code to every copy: rotate (`setup.sh --rotate`) and ship a release telling people to reinstall |
| Cut release deploy key (SSH) | the `cut-release` environment on GitHub, and nowhere else | run `setup-cut-release.sh --new-key` | it can push to `main` unreviewed and make release tags, but cannot sign an update: delete it under Settings > Deploy keys, then `--new-key` |
| Apple Developer ID certificate (`.p12`) + password | the `release-apple` environment, password manager | make a new one; same Team ID, updates keep working | revoke it at developer.apple.com |
| App Store Connect API key (`.p8`) | the `release-apple` environment, password manager | make a new one | revoke it in App Store Connect |
| Apple Distribution certificate for the iPhone demo (`.p12`, with a password made anew each time it is stored) | the `testflight` environment; its key and certificate in `~/Lake-release-keys/testflight/` | make a new one: delete that folder's `distribution.*` files and run `setup-testflight.sh` | it can sign an iPhone app as the team, but such an app installs nowhere until Apple takes it as an upload, which needs the key in the next row too: revoke it at developer.apple.com > Certificates (builds already in TestFlight keep working) |
| Upload key for the iPhone demo (App Store Connect API key, `.p8`, role Developer; Lake's notarization key if it is on the Mac) | the `testflight` environment, `~/Lake-release-keys/` | make a new one with `setup-testflight.sh` | it can do what a Developer of the Apple account can: upload builds of any of the account's apps, see the apps and their TestFlight builds, have Apple notarize Mac software. It cannot manage users, sign agreements, change prices, make an app, submit one to the App Store or make distribution certificates. With the certificate above it could upload a build of the demo that the internal testers are offered in TestFlight; nothing reaches the App Store or outside testers that way. Revoke it in App Store Connect > Users and Access > Integrations |
| Provisioning profile for the iPhone demo, and the Team ID | the `testflight` environment | download the profile again from developer.apple.com | nothing: neither is a secret |

The public half of the updater key is the `LAKE_UPDATER_PUBKEY` variable and is compiled into
every build; release.yml refuses to finish if any installer does not verify against it.

**Who can read the updater key.** A build runs the build scripts of several hundred
third-party packages, and anything a job can read, they can read. So:

- The key is a secret of the `release` environment and of nothing else. Only release tags and
  `main` may use that environment, and each run that asks for it waits for an approval, by
  any one of the environment's reviewers. The sign job asks when the builds start and waits
  for them itself, so the approval does not have to come at the end; if a build fails after
  that, nothing is signed, and running the failed jobs again asks again. A build that only
  got no machine is built again inside the same run, under the approval already given: the
  approval is for signing what that run's builds of that tag make, and that has not changed.
- Only two jobs name that environment: release.yml's `sign` and feed.yml's `rollback`. Neither
  compiles anything; they install the locked Tauri CLI without running any package's install
  script, and sign. `test_release.py` fails if a job that builds ever names the key.
- Build jobs get a read-only token and no secret (macOS: the Apple ones only). Tauri wants a
  key at build time to write the macOS update archive, so `build.sh` makes one that lives for
  the length of the build and deletes its signatures; Lake never trusts it.
- Every third-party action is pinned to a commit, and release builds use no caches.

What this does not do: the sign job signs what the build jobs made. A build machine that was
tampered with could still produce a bad installer for that one release. It could not take the
key away with it, which is the difference between one bad release you can pull and every
installed copy being someone else's.

`setup.sh` can be run again at any time: with the same key on the Mac it repairs GitHub's
side and changes no key. It refuses to make a second key, or to act when it cannot read what
GitHub holds.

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
(`Entitlements.plist`, checked by the build) and notarizes. A version that is still a draft
can be built again, signed this time: `gh workflow run release.yml -f tag=vX`. A published
version's files never change (the feed carries their signatures); the next version is signed.

## The iPhone demo on TestFlight

The iOS demo app (`apps/ios`) is not part of a Lake release. `ios-testflight.yml` builds it
on one of GitHub's Macs and sends it to TestFlight, so that it reaches an iPhone without a
Mac that runs a current Xcode: Actions > **iOS demo to TestFlight** > Run workflow, with the
branch that holds the app. Some minutes after the run ends, the build shows in the TestFlight
app of the team's internal testers. Builds for internal testers need no review by Apple and
stay installable for 90 days.

Once, on your Mac: `scripts/release/setup-testflight.sh`. It makes a private key and a
certificate request, then opens Apple's pages one at a time and checks what comes back from
each: an Apple Distribution certificate for that request, the app's bundle id, an App Store
provisioning profile that ties the two together, and an App Store Connect API key with the
role Developer (Lake's notarization key is one and is used if it is on the Mac). It stores
them in the `testflight` environment (only `main` can use it) and walks you through the two
things only Apple's website can do: making the app in App Store Connect, and adding yourself
to an internal tester group. It can be run again at any point.

- **The lowest key Apple offers.** Uploading a build needs the role Developer or higher, and
  Apple has no key that is limited to one app. Letting Apple keep the certificate ("cloud
  signing") would take an Admin key, so the certificate is the team's own and the key is
  asked for one thing, the upload. What each stored item could do if it leaked is in the
  table under "Keys and where they live".
- **Two jobs.** `build` compiles the app and all it depends on with no secret, without
  signing. `sign` gets that app, puts the certificate in a keychain that lasts as long as the
  step, and has Apple's `xcodebuild` sign the app with it and upload it. It checks nothing
  out and compiles nothing; `test_release.py` fails if a job that builds ever names a
  TestFlight secret, or if the sign job asks Apple to manage signing.
- **No recordings.** The repository, the workflow's logs and the app it builds are public.
  The build stops if a clip is in `apps/ios` or in the finished app. Your own clips reach the
  app on the phone, by AirDrop or from Files.
- **No cost.** Both jobs run on `macos-26`, a standard runner, free for a public repository.
  On days GitHub is short of Macs a job waits, and is cancelled after 15 minutes without one;
  `retry-release.yml` starts it again, up to three times.
- Each run's build number is the run's number, so Apple never sees one twice.
- The certificate lasts a year, and so does the profile. When they run out, the sign job
  says so: delete `distribution.*` and `testflight.mobileprovision` in
  `~/Lake-release-keys/testflight/` and run the setup again.

Not yet run against Apple: the setup's pages, the signing and the upload. The first run is
the test.

## Settings the builds read

| Variable | Default | Meaning |
|---|---|---|
| `LAKE_UPDATER_PUBKEY` | (set by setup.sh) | public key compiled into Lake |
| `LAKE_UPDATE_URL` | the `feed` release of this repository | the feed, with `{channel}`. Compiled into Lake, so changing host later needs one release that points at the new one. Anything that serves the two files works: a public repository, Cloudflare R2, a Worker route on dropletaudio.com |
| `LAKE_UPDATE_CONSENT` | `on` | `on` (checks on until turned off), `opt-in` (off until turned on) or `ask` (first-launch question) |
| `LAKE_DOWNLOAD_BASE` | this repository's releases | where the manifests say installers are, if a proxy serves them |

The repository is public, so its release files and the `feed` release are what every installed
Lake downloads, with no account. Moving the feed to another host (a dropletaudio.com route, R2)
later takes one `LAKE_UPDATE_URL` change and one release that carries the new URL.

## Sizes

Every build of `main` measures what a person downloads and what lands on disk,
per OS, with `scripts/release/sizes.py`: the table is in the run's summary and
each number is a check annotation, so it reads back through the GitHub API.
Windows is measured by installing the NSIS build silently on the runner.
