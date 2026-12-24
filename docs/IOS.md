# The iOS demo app (`apps/ios`)

A demo, not a product: it shows a clip from a Droplet becoming a memory on an iPhone, with
nothing leaving the phone, and it measures how long each step takes. It is not in Lake's
releases and CI does not build it.

```
apps/ios/DropletKit       Swift package, no Apple frameworks: builds and is checked on Linux too
  Sources/DropletKit        the Bluetooth protocol, fetching clips with resume, a simulated Droplet, timings
  Sources/LakeBridge        Lake's core from Swift (crates/lake-ffi, docs/FFI.md); what happens to a clip
  Sources/DropletKitChecks  the checks; `droplet-kit-check` runs them, XCTest too
apps/ios/DropletSpeech    Parakeet v3 through FluidAudio, as Lake's recogniser
apps/ios/Droplet          the app: screens, CoreBluetooth, AccessorySetupKit, notifications
apps/ios/project.yml      the Xcode project, made by XcodeGen
apps/ios/scripts          build Lake's core for the phone, fetch the model, copy demo clips
```

## What it does

A press on a Droplet saves a clip. The Droplet tells the phone; the phone fetches one
microphone first (about half the bytes), runs Lake's pipeline on it and shows the words on
the lock screen; then it fetches the whole clip, keeps it and makes the memory, which
replaces the first notification. Labels come from Lake's rules (a "remind me" is a
Reminder). Screens: Today, a memory with playback and transcript, the sheet that asks
before anything would go to a cloud model (in this demo "Send once" answers "Not connected
in this demo"), Timings, and the Droplet tab.

The Droplet is one of two things:

- **Simulated**: "Simulate a press" serves one of the demo's clips through the same
  protocol code, at once or paced at 600 kbit/s, about what an iPhone gets from an nRF5340.
  Only the radio is simulated; speech, rules, storage and the notification are real.
  With no clip in the demo there is nothing to press: the app says so and offers to add
  some ([Your own clips](#your-own-clips)).
- **Real**: the nRF5340 DK running `firmware/ble_standin` of droplet-device, which serves
  stored clips over the protocol in that repository's `docs/BLE.md`. Set it up from the
  Droplet tab (AccessorySetupKit). The app holds a connection request open, so iOS wakes or
  restarts it when the Droplet has a clip, also with the phone locked or the app swiped away.

The phone never deletes from a Droplet: the delete command is not in the app's code, and a
check fails if the simulated Droplet ever receives it.

## Build

Needs a Mac with Xcode 26 (the FluidAudio dependency is asked for without its default
traits, which needs Swift 6.2), Rust, CMake and XcodeGen, and an iPhone on iOS 18 or later.

```sh
apps/ios/scripts/fetch-model.sh          # the speech model, about 630 MB, once
apps/ios/scripts/copy-clips.sh           # optional: your own clips, built in
mkdir -p apps/ios/Models apps/ios/DemoClips
xcodegen generate --spec apps/ios/project.yml
open apps/ios/Droplet.xcodeproj          # pick your team under Signing, then Run
```

Xcode runs `scripts/build-core.sh` before each build: `cargo build -p lake-ffi` for
`aarch64-apple-ios` (or the simulator). `apps/ios/Models`, `DemoClips`, `build` and the
`.xcodeproj` are not in git. Never commit a recording.

Why FluidAudio without traits: its text-normalising and text-to-speech parts link a
prebuilt Rust library, and two Rust static libraries in one binary clash (FluidAudio issues
880 and 888). The app needs neither part.

## Your own clips

The simulated Droplet plays clip files as a Droplet stores them (`raw/*.drp` in a Lake
library), or as droplet-device's `droplet_sync.py --keep-raw` saves them (the same bytes
behind a `DRP1` header). They reach the app in one of three ways, and never through this
repository:

- **AirDrop**: send the files from the Mac to the phone and choose Droplet. The app says it
  opens `.drp` files, so iOS offers it.
- **Files**: "Add clips from Files" on the Droplet tab, for clips already on the phone.
- **Built in**, for a build on your own Mac: `scripts/copy-clips.sh` copies a few into
  `apps/ios/DemoClips` before the build.

`scripts/bench/ios-demo-clips.sh` gathers your newest clips into a folder on the Desktop,
ready to AirDrop. Added clips are kept in the app's `Documents/DemoClips`, each once; a
file that holds no recording (a FLAC, a WAV) is refused, and the Droplet tab says what a
clip is. Deleting the app removes them.

## What an upload to Apple needs

The app carries what App Store Connect checks before it takes a build for TestFlight: an
icon (Lake's), `PrivacyInfo.xcprivacy` (nothing collected, nobody tracked, and the reasons
for the system calls Apple wants one for), a line saying why it uses Bluetooth, and
`ITSAppUsesNonExemptEncryption`. Apple took the first build on 24 December 2026.

## Checks

```sh
cargo build -p lake-ffi
cd apps/ios/DropletKit
swift run -Xlinker -L../../../target/debug droplet-kit-check     # anywhere with Swift 5.8+
swift test -Xlinker -L../../../target/debug                      # where XCTest is
```

They cover the protocol's bytes, answers split at every packet size, a damaged answer, a
fetch that resumes after the link drops, a sync that fetches each clip once, a Droplet
without `READ_CHANNEL`, clips a person adds being kept once and served, and a clip going
through Lake's real core to a memory with the label the rules give it. The app target (screens, Bluetooth, pairing, speech) has no
automated test; it is tried on a phone.

## Network

The app makes no network request and has no code that could. The speech model is fetched
when the app is built, by `scripts/fetch-model.sh` ([NETWORK.md](NETWORK.md)).

## Timings

Every arrival appends a line to `timings.jsonl` in the app's Documents folder (share it
from the Timings screen). Per clip: `first_text_ms` from the press (or the Droplet's event)
to the first words shown; `speech_transfer_ms` and `speech_bytes` for the one microphone;
`preview_ms` in Lake for it, of which `preview_recogniser_ms` in the model; `whole_transfer_ms`
and `whole_bytes`; `import_ms` and `import_recogniser_ms`; `total_ms`; `packet_size`;
`scenario` and `link`; `failure` if it did not finish.

## Not here yet

- The real Droplet has no radio firmware; the DK stand-in serves stored clips.
- No learned router on the phone: labels are the rules' alone.
- Speaker labels, sync with a computer's library, and any cloud model.
