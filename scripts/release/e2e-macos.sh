#!/bin/bash
# On a Mac, with the app CI has just built: install it with scripts/install-macos.sh
# the way a person would, open it, and check what only a real Mac can show.
#
#   scripts/release/e2e-macos.sh dist      # dist/ holds Lake_<version>_<arch>.app.tar.gz (collect.py)
#
# 1. The installer's own tests (test_release.py MacInstaller) with macOS's tools.
# 2. The real archive, served as a release on this computer, installs into a
#    scratch Applications folder.
# 3. The program inside the app is called Lake, and the running process too;
#    the app's signature verifies and carries the microphone entitlement.
# 4. Lake stays up, and at launch it rewrites an "Open Lake at login" entry that
#    points somewhere else, so the entry always starts this copy.
#
# It writes ~/Library/LaunchAgents/audio.droplet.lake.plist and removes it again;
# do not run it on a Mac where you use Lake.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
dist="$(cd "${1:?usage: e2e-macos.sh <folder with the collected archive>}" && pwd)"
[[ "$(uname -s)" == "Darwin" ]] || { echo "this test runs on a Mac" >&2; exit 2; }

say() { printf '\n== %s\n' "$*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

agent="$HOME/Library/LaunchAgents/audio.droplet.lake.plist"
[[ ! -e "$agent" ]] || fail "$agent exists: this Mac has Lake set to open at login. Not touching it."

version="$(python3 "$ROOT/scripts/release/version.py" current)"
case "$(uname -m)" in arm64) arch=aarch64 ;; *) arch=x64 ;; esac
archive="$dist/Lake_${version}_${arch}.app.tar.gz"
[[ -f "$archive" ]] || fail "no $archive"

work="$(mktemp -d)"
server=""
lake=""
cleanup() {
  [[ -z "$lake" ]] || kill "$lake" 2>/dev/null || true
  [[ -z "$server" ]] || kill "$server" 2>/dev/null || true
  rm -f "$agent"
  rm -rf "$work"
}
trap cleanup EXIT

say "1/4 The installer's tests, with this Mac's tools"
python3 "$ROOT/scripts/release/test_release.py" MacInstaller

say "2/4 Install Lake $version from a release served on this computer"
port=18473
site="$work/site"
mkdir -p "$site/feed" "$site/v$version" "$work/Applications"
cp "$archive" "$site/v$version/"
(cd "$site/v$version" && shasum -a 256 Lake_* > SHA256SUMS.txt)
# the channel file, written by the code that writes the real one
python3 - "$ROOT" "$site" "$version" "http://127.0.0.1:$port" <<'PY'
import sys
from pathlib import Path
root, site, version, base = sys.argv[1:]
sys.path.insert(0, f"{root}/scripts/release")
import feed
folder = Path(site) / f"v{version}"
for a in folder.glob("*.app.tar.gz"):
    a.with_name(a.name + ".sig").write_text("not checked by the installer\n")
f = feed.Feed(Path(site) / "feed")
f.publish(feed.build_manifest(version, folder, f"{base}/v{version}", "notes", "2026-12-21T00:00:00Z"))
f.promote(version, allow_prerelease=True)
f.render()
PY
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$site" >"$work/server.log" 2>&1 &
server=$!
for _ in $(seq 1 50); do curl -fsS -o /dev/null "http://127.0.0.1:$port/feed/stable.json" 2>/dev/null && break; sleep 0.2; done

LAKE_FEED_BASE="http://127.0.0.1:$port/feed" "$ROOT/scripts/install-macos.sh" \
  --to "$work/Applications" --no-open --open-at-login
app="$(cd "$work/Applications" && pwd -P)/Lake.app"
exe="$app/Contents/MacOS/Lake"

say "3/4 The app and the program inside it are called Lake"
[[ -x "$exe" ]] || fail "no program at $exe"
[[ ! -e "$app/Contents/MacOS/lake-desktop" ]] || fail "the app still holds a program called lake-desktop"
for key in CFBundleExecutable CFBundleName; do
  got="$(defaults read "$app/Contents/Info.plist" "$key")"
  [[ "$got" == "Lake" ]] || fail "$key is \"$got\", not Lake"
done
[[ "$(defaults read "$app/Contents/Info.plist" CFBundleShortVersionString)" == "$version" ]] || fail "the installed app is not $version"
# Apple silicon runs no program without a signature, and an app whose seal is
# broken is "damaged". Unpacked from the archive, the signature must still hold
# and carry the microphone entitlement (without it a recording is silence).
codesign --verify --deep --strict "$app" || fail "the installed app's signature does not verify"
codesign --display --entitlements - --xml "$app" 2>/dev/null | grep -q "com.apple.security.device.audio-input" \
  || fail "the installed app has no microphone entitlement"
[[ "$(plutil -extract ProgramArguments.0 raw -o - "$agent")" == "$exe" ]] || fail "the installer's login entry does not start $exe"
plutil -lint "$agent" >/dev/null

say "4/4 Lake opens, stays open, and points its login entry at itself"
# an entry left by a copy of Lake that has since moved
plutil -replace ProgramArguments.0 -string "/somewhere/else/Lake.app/Contents/MacOS/Lake" "$agent"
plutil -remove AbandonProcessGroup "$agent"
LAKE_LIBRARY="$work/Library" "$exe" >"$work/lake.log" 2>&1 &
lake=$!
fixed=0
for _ in $(seq 1 40); do
  kill -0 "$lake" 2>/dev/null || { cat "$work/lake.log"; fail "Lake exited"; }
  if [[ "$(plutil -extract ProgramArguments.0 raw -o - "$agent" 2>/dev/null)" == "$exe" ]]; then fixed=1; break; fi
  sleep 0.5
done
(( fixed )) || { cat "$work/lake.log"; plutil -p "$agent"; fail "Lake did not rewrite its login entry"; }
[[ "$(plutil -extract AbandonProcessGroup raw -o - "$agent")" == "true" ]] || fail "the login entry would end a Lake that restarts to update (no AbandonProcessGroup)"
[[ "$(plutil -extract Label raw -o - "$agent")" == "audio.droplet.lake" ]] || fail "the login entry has another label"
[[ "$(plutil -extract RunAtLoad raw -o - "$agent")" == "true" ]] || fail "the login entry does not run at login"
plutil -lint "$agent" >/dev/null
pgrep -x Lake >/dev/null || fail "no process called Lake (ps shows: $(ps -p "$lake" -o comm=))"
sleep 8
kill -0 "$lake" 2>/dev/null || { cat "$work/lake.log"; fail "Lake did not stay open"; }
if grep -qiE 'panicked|segmentation fault' "$work/lake.log"; then cat "$work/lake.log"; fail "Lake logged a panic"; fi
kill "$lake"; wait "$lake" 2>/dev/null || true
lake=""

echo
echo "OK: Lake $version installs with the script, is called Lake, and keeps its login entry pointed at itself"
