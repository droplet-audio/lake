#!/usr/bin/env bash
# Build the iOS demo app (docs/IOS.md) and put it on your iPhone, or in the
# simulator when no iPhone is plugged in.
# 1) gets the branch; 2) fetches the speech model (about 630 MB, once);
# 3) copies a few of your own Droplet clips into the app for "Simulate a
# press"; 4) builds Lake's core and the app; 5) installs and opens it.
#
# Run on the Mac, iPhone plugged in and unlocked:
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/feat/add-ios-demo-app/scripts/bench/try-ios-demo.sh)
# Override with REPO=... LIBRARY=... TEAM=<Apple team id> BUNDLE_ID=... if yours differ.
#   SIM=1   use the simulator even if an iPhone is plugged in
# Your recordings go from your Lake library to your own phone and nowhere else.
set -euo pipefail

REPO="${REPO:-$HOME/Projects/droplet/lake}"
LIBRARY="${LIBRARY:-$HOME/Lake}"
BRANCH="${BRANCH:-feat/add-ios-demo-app}"
BUNDLE_ID="${BUNDLE_ID:-audio.droplet.demo}"
LOG=/tmp/droplet-ios-build.log

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
fail() { printf '\n\033[31mSTOPPED: %s\033[0m\n' "$*"; exit 1; }

say "1/6 Check the tools"
[ -d "$REPO/.git" ] || fail "no lake clone at $REPO (set REPO=...)"
command -v xcodebuild >/dev/null || fail "Xcode is not installed"
XCODE="$(xcodebuild -version 2>/dev/null | head -1 | awk '{print $2}')"
echo "Xcode $XCODE"
[ "${XCODE%%.*}" -ge 26 ] 2>/dev/null || fail "this needs Xcode 26 or later (you have ${XCODE:-none}): update Xcode from the App Store, open it once, then run this again"
export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
command -v cargo >/dev/null || fail "Rust is not installed (Lake needs it too): https://rustup.rs"
need=""
command -v xcodegen >/dev/null || need="$need xcodegen"
command -v cmake >/dev/null || need="$need cmake"
if [ -n "$need" ]; then
  command -v brew >/dev/null || fail "missing:$need, and Homebrew is not installed to get them (https://brew.sh)"
  echo "installing:$need"
  # shellcheck disable=SC2086
  brew install $need
fi

say "2/6 Get the app ($BRANCH)"
cd "$REPO"
[ -z "$(git status --porcelain)" ] || fail "uncommitted changes in $REPO; commit or stash them first"
git fetch origin "$BRANCH"
git checkout -B "$BRANCH" FETCH_HEAD
IOS="$REPO/apps/ios"

say "3/6 The speech model and your clips"
"$IOS/scripts/fetch-model.sh"
"$IOS/scripts/copy-clips.sh" "$LIBRARY" 6
mkdir -p "$IOS/Models" "$IOS/DemoClips"

say "4/6 Find the iPhone"
UDID=""; PHONE=""
if [ -z "${SIM:-}" ]; then
  FOUND="$(xcrun xcdevice list --timeout 5 2>/dev/null | /usr/bin/python3 -c '
import json, sys
try:
    devices = json.load(sys.stdin)
except Exception:
    devices = []
for d in devices:
    if d.get("simulator") or d.get("platform") != "com.apple.platform.iphoneos":
        continue
    if not d.get("available", True):
        continue
    print("%s\t%s, iOS %s (%s)" % (d["identifier"], d.get("modelName", "iPhone"),
                                   d.get("operatingSystemVersion", "?"), d.get("name", "")))
    break
' || true)"
  UDID="${FOUND%%$'\t'*}"; PHONE="${FOUND#*$'\t'}"
fi
if [ -n "$UDID" ]; then
  echo "iPhone: $PHONE"
  SDK=iphoneos
  TEAM="${TEAM:-$(security find-certificate -a -c "Apple Development" -p 2>/dev/null |
    openssl x509 -noout -subject 2>/dev/null | sed -n 's/.*OU *= *\([A-Z0-9]\{10\}\).*/\1/p' | head -1)}"
  if [ -z "$TEAM" ]; then
    (cd "$IOS" && xcodegen generate --quiet)
    open "$IOS/Droplet.xcodeproj"
    fail "Xcode has no signing certificate yet. I opened the project: in Xcode, Settings > Accounts, sign in with your Apple ID; then click Droplet in the sidebar > Signing & Capabilities > pick your Team. Then run this again."
  fi
  echo "signing team: $TEAM"
  DEST=(-destination "id=$UDID" -allowProvisioningUpdates "DEVELOPMENT_TEAM=$TEAM" "PRODUCT_BUNDLE_IDENTIFIER=$BUNDLE_ID")
else
  [ -n "${SIM:-}" ] || echo "No iPhone found (plugged in, unlocked, trusted this Mac?). Using the simulator: everything but Bluetooth works there."
  SDK=iphonesimulator
  UDID="$(xcrun simctl list devices available -j | /usr/bin/python3 -c '
import json, sys
best = None
for runtime, devices in json.load(sys.stdin)["devices"].items():
    if "iOS" not in runtime:
        continue
    for d in devices:
        if d["name"].startswith("iPhone"):
            best = max(best or (runtime, d["udid"]), (runtime, d["udid"]))
print(best[1] if best else "")
')"
  [ -n "$UDID" ] || fail "no iPhone simulator installed: open Xcode > Settings > Components and get an iOS simulator"
  DEST=(-destination "id=$UDID" CODE_SIGNING_ALLOWED=NO)
fi

say "5/6 Build (Lake's core the first time: about ten minutes)"
(cd "$IOS" && xcodegen generate --quiet)
if ! xcodebuild -project "$IOS/Droplet.xcodeproj" -scheme Droplet -configuration Debug \
     -derivedDataPath "$IOS/build/xcode" -skipPackagePluginValidation -skipMacroValidation \
     "${DEST[@]}" build >"$LOG" 2>&1; then
  grep -E "error:|error\[|STOPPED|ld: |Undefined symbol" "$LOG" | head -40 || tail -40 "$LOG"
  grep -E "error:|error\[|ld: |Undefined symbol" "$LOG" | head -60 | pbcopy || true
  fail "the build failed. The errors above are on your clipboard: paste them to Claude. Full log: $LOG"
fi
APP="$IOS/build/xcode/Build/Products/Debug-$SDK/Droplet.app"
[ -d "$APP" ] || fail "the build made no app at $APP (see $LOG)"

say "6/6 Install and open"
if [ "$SDK" = iphoneos ]; then
  xcrun devicectl device install app --device "$UDID" "$APP" >>"$LOG" 2>&1 \
    || { tail -15 "$LOG"; fail "could not install. On the iPhone: Settings > Privacy & Security > Developer Mode on (it restarts), then run this again"; }
  xcrun devicectl device process launch --device "$UDID" "$BUNDLE_ID" >>"$LOG" 2>&1 \
    || echo "Installed. If it did not open: on the iPhone, Settings > General > VPN & Device Management > trust your developer certificate, then tap Droplet."
else
  xcrun simctl boot "$UDID" 2>/dev/null || true
  open -a Simulator
  xcrun simctl install "$UDID" "$APP"
  xcrun simctl launch "$UDID" "$BUNDLE_ID" >/dev/null
fi

cat <<'CARD'

Done. Droplet is open. The first start prepares the speech model: a minute or two.

WITHOUT the dev kit (Droplet tab > Simulate a press):
  1. Lock the phone right after the press: the words arrive on the lock screen,
     then the notification changes to the finished memory.
  2. Today lists it. Open it: Play, tap a line to jump, "Ask a cloud model".
  3. Timings shows what each step took.

WITH the dev kit (after flash-standin.sh): Button 2 on the kit, then
Droplet tab > Set up a Droplet. Then press Button 1 on the kit in each of these:
  A. app open
  B. phone locked
  C. app swiped away
  D. walk out of range, press, walk back
  E. phone restarted (unlock it once first), app not opened
After each, check the lock screen and the Timings tab, then share the timings
file from the Timings tab back to Claude.
CARD
