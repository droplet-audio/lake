#!/usr/bin/env bash
# End-to-end test of Lake updating itself, with real builds, on Linux.
#
# Builds the committed HEAD twice as AppImages (OLD and NEW version numbers)
# exactly as a release does: build.sh without the release key, then sign.py
# with it (a throwaway one made here). Serves a feed made by feed.py on
# localhost, then runs the installed AppImage under a virtual display and
# checks what is on disk after each quit:
#
#   1 upgrade     OLD finds NEW, downloads and verifies it, installs it on quit
#   2 up to date  NEW finds NEW and changes nothing
#   3 pulled      the feed goes back to OLD without a rollback: NEW stays
#   4 rollback    a signed rollback for NEW: it goes back to OLD on quit
#   5 relabelled  a feed calling NEW's file "OLD+1": refused (signed version)
#   6 wrong sig   a feed pairing NEW's file with OLD's signature: refused
#   7 other key   NEW signed by a key Lake was not built to trust: refused
#   8 slow link   a download that takes longer than any request timeout, but
#                 never stops: installed
#   9 stalled     a download that hangs after the first megabyte: given up
#                 after 30 s of silence, nothing installed
#  10 restart     OLD finds NEW; a click on "Restart to update" installs it and
#                 reopens Lake as NEW
#
#   scripts/release/e2e-linux.sh            (needs: pnpm install in apps/desktop,
#                                            Tauri's apt packages, xvfb, xdotool,
#                                            python-xlib, minisign; libfuse2
#                                            makes each launch quicker)
# Takes about 12 minutes the first time (two release builds), 3 after.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
HERE="$ROOT/scripts/release"
WORK="${E2E_DIR:-$(mktemp -d /tmp/lake-e2e.XXXXXX)}"
OLD="${E2E_OLD:-9.0.0}"
NEW="${E2E_NEW:-9.0.1}"
PORT="${E2E_PORT:-18765}"
FEATURES="${E2E_CARGO_ARGS:---no-default-features}"   # no speech engine: faster, no model download
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/e2e}"
TAURI="$ROOT/apps/desktop/node_modules/.bin/tauri"
SIGN="$TAURI signer sign -p ''"   # + -f <key>

if [[ -z "${DISPLAY:-}" ]]; then
  exec xvfb-run -a -s "-screen 0 1280x800x24" "$0" "$@"
fi

pass=0
runs=0
ok() { pass=$((pass + 1)); printf '\033[32mPASS\033[0m %s\n' "$*"; }
fail() { printf '\033[31mFAIL\033[0m %s\n' "$*"; [[ -f "$WORK/run.log" ]] && tail -40 "$WORK/run.log"; exit 1; }
step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

[[ -x "$TAURI" ]] || fail "run 'pnpm install' in apps/desktop first"
for tool in minisign xdotool; do
  command -v "$tool" >/dev/null || fail "$tool is not installed"
done
mkdir -p "$WORK"
echo "work folder: $WORK"

# ---------- key and builds ----------
step "throwaway release key (and one Lake must not trust)"
[[ -f "$WORK/key" ]] || "$TAURI" signer generate --ci -p "" -w "$WORK/key" >/dev/null
[[ -f "$WORK/other.key" ]] || "$TAURI" signer generate --ci -p "" -w "$WORK/other.key" >/dev/null
PUBKEY="$(cat "$WORK/key.pub")"

build() {
  local v="$1" src="$WORK/src-$1"
  if [[ -f "$WORK/dist-$v/Lake_${v}_amd64.AppImage" ]]; then
    echo "reusing the $v build"
    return
  fi
  step "build $v"
  rm -rf "$src"; git -C "$ROOT" worktree prune
  git -C "$ROOT" worktree add -q --detach "$src" HEAD
  sed -i -E '/^\[workspace\.package\]/,/^\[/ s/^version = ".*"/version = "'"$v"'"/' "$src/Cargo.toml"
  ln -s "$ROOT/apps/desktop/node_modules" "$src/apps/desktop/node_modules"
  # the release's own build script: no release key in the build, only its public half
  # shellcheck disable=SC2086  # $FEATURES may hold several cargo arguments
  LAKE_UPDATER_PUBKEY="$PUBKEY" LAKE_E2E_INSECURE_FEED=1 \
  LAKE_UPDATE_URL="http://127.0.0.1:$PORT/{channel}.json?v={{current_version}}&os={{target}}&arch={{arch}}&kind={{bundle_type}}" \
    "$src/scripts/release/build.sh" --bundles appimage -- $FEATURES
  local b="$CARGO_TARGET_DIR/release/bundle/appimage"
  [[ -z "$(find "$CARGO_TARGET_DIR/release/bundle" -name '*.sig')" ]] || fail "the build left a signature behind"
  rm -rf "$WORK/dist-$v.tmp"; mkdir -p "$WORK/dist-$v.tmp"
  cp "$b/Lake_${v}_amd64.AppImage" "$WORK/dist-$v.tmp/"
  # and the release's own signing step, with the release key
  python3 "$HERE/sign.py" sign --dir "$WORK/dist-$v.tmp" --version "$v" --sign-cmd "$SIGN -f $WORK/key"
  rm -rf "$WORK/dist-$v"; mv "$WORK/dist-$v.tmp" "$WORK/dist-$v"
  git -C "$ROOT" worktree remove --force "$src"
}
build "$OLD"
build "$NEW"
sha() { sha256sum "$1" | cut -d' ' -f1; }
SHA_OLD="$(sha "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage")"
SHA_NEW="$(sha "$WORK/dist-$NEW/Lake_${NEW}_amd64.AppImage")"
[[ "$SHA_OLD" != "$SHA_NEW" ]] || fail "the two builds are identical"

step "signatures match the release key and carry their version"
for v in "$OLD" "$NEW"; do
  python3 "$HERE/sign.py" verify --dir "$WORK/dist-$v" --version "$v" --pubkey "$PUBKEY" || fail "$v's signature does not verify"
done
ok "both builds verify against the release key, each bound to its version"

# ---------- feed server ----------
SERVE="$WORK/serve"
mkdir -p "$SERVE"
cp "$WORK/dist-$OLD/"*.AppImage "$WORK/dist-$NEW/"*.AppImage "$SERVE/"
python3 "$HERE/e2e_server.py" "$SERVE" "$PORT" >"$WORK/http.log" 2>&1 &
HTTP_PID=$!
trap 'kill $HTTP_PID 2>/dev/null || true' EXIT
sleep 1

manifests() {
  for v in "$OLD" "$NEW"; do
    python3 "$HERE/feed.py" manifest --version "$v" --dir "$WORK/dist-$v" \
      --base-url "http://127.0.0.1:$PORT" --notes-file <(echo "- Lake $v.") --out "$WORK/release-$v.json" >/dev/null
  done
}
fresh_feed() {
  rm -rf "$WORK/feed"; mkdir -p "$WORK/feed"
  python3 "$HERE/feed.py" publish --feed "$WORK/feed" "$WORK/release-$OLD.json" >/dev/null
  python3 "$HERE/feed.py" promote --feed "$WORK/feed" "$OLD" >/dev/null
  python3 "$HERE/feed.py" publish --feed "$WORK/feed" "$WORK/release-$NEW.json" >/dev/null
  python3 "$HERE/feed.py" promote --feed "$WORK/feed" "$NEW" >/dev/null
}
serve_feed() { cp "$WORK/feed/"*.json "$SERVE/"; }
manifests

# ---------- running Lake ----------
APP="$WORK/home/Applications/Lake.AppImage"
CONFIG="$WORK/home/.config/audio.droplet.lake"
# An AppImage mounts itself where FUSE is there (libfuse2, /dev/fuse), as on a
# person's computer. Without FUSE it unpacks all of itself to /tmp first, on
# every launch: about 25 s each on a GitHub runner. E2E_UNPACK=1 forces that.
HOW=(--)
if [[ -n "${E2E_UNPACK:-}" ]] || [[ ! -c /dev/fuse ]] || ! command -v fusermount >/dev/null \
  || ! ldconfig -p | grep -q 'libfuse\.so\.2'; then
  HOW=(APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1)
  echo "no FUSE here: each launch unpacks the AppImage first"
fi
# No desktop session bus for Lake. A headless machine such as a GitHub runner
# has a bus with no desktop behind it: GTK asks it for the desktop's settings
# at startup and waits 25 s for an answer that never comes, on every launch.
# With no bus to ask, Lake starts at once (it asks for nothing it needs).
NO_BUS="unix:path=$WORK/no-session-bus"
install_app() { mkdir -p "$(dirname "$APP")"; cp "$1" "$APP"; chmod +x "$APP"; }

# run Lake until the log matches $1, then close its window and wait for it to quit
run_until() {
  local pattern="$1"
  mkdir -p "$CONFIG"
  echo '{"auto": true, "channel": "stable"}' > "$CONFIG/updates.json"   # a check is due at once
  : > "$WORK/run.log"
  env "${HOW[@]}" \
  HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" XDG_DATA_HOME="$WORK/home/.local/share" \
  LAKE_LIBRARY="$WORK/library" DBUS_SESSION_BUS_ADDRESS="$NO_BUS" \
  WEBKIT_DISABLE_COMPOSITING_MODE=1 RUST_LOG="${E2E_RUST_LOG:-info}" \
    "$APP" >"$WORK/run.log" 2>&1 &
  local pid=$!
  local t=0 began=$SECONDS timer=""
  if [[ -n "${E2E_TRACE:-}" ]]; then   # every line Lake prints, with the time it arrived
    ( tail -n +1 -F "$WORK/run.log" 2>/dev/null | while IFS= read -r l; do printf '%s %s\n' "$(date -u +%T)" "$l"; done > "$WORK/run.timed" ) &
    timer=$!
  fi
  until grep -Eq "$pattern" "$WORK/run.log"; do
    sleep 1; t=$((t + 1))
    if [[ -n "${E2E_TRACE:-}" ]] && (( t == 12 )); then   # still starting after 12 s: what is it waiting for?
      echo "    --- processes at 12 s"; pstree -ap "$pid" 2>/dev/null | cut -c1-160 | head -30 | sed 's/^/    /' || true
      echo "    --- system calls for 3 s"; sudo -n timeout 3 strace -f -tt -p "$pid" 2>&1 | cut -c1-200 | head -60 | sed 's/^/    /' || true
    fi
    kill -0 "$pid" 2>/dev/null || fail "Lake exited before logging /$pattern/"
    (( t < 120 )) || { kill "$pid"; fail "no /$pattern/ within 120 s"; }
  done
  local logged=$SECONDS
  python3 "$HERE/e2e_close.py" Lake >/dev/null || { kill "$pid"; fail "could not close Lake's window"; }
  t=0
  while kill -0 "$pid" 2>/dev/null; do
    sleep 1; t=$((t + 1))
    (( t < 60 )) || { kill "$pid"; fail "Lake did not quit within 60 s of closing its window"; }
  done
  # where a run's time went, and its log kept for a failed job's artifact
  runs=$((runs + 1)); cp "$WORK/run.log" "$WORK/run-$runs.log"
  echo "  (run $runs: $((logged - began)) s to the log line, $((SECONDS - logged)) s to quit)"
  if [[ -n "${E2E_TRACE:-}" ]]; then   # Lake's own log lines, with their times
    echo "    launched $(date -u -d "@$(( $(date +%s) - SECONDS + began ))" +%T)"
    sleep 1; pkill -P "$timer" tail 2>/dev/null || true; kill "$timer" 2>/dev/null || true
    sed 's/\x1b\[[0-9;]*m//g' "$WORK/run.timed" | cut -c1-220 | head -80 | sed 's/^/    /'
  fi
}
installed_is() { [[ "$(sha "$APP")" == "$1" ]]; }

# 1
step "1 upgrade: $OLD finds $NEW and installs it on quit"
fresh_feed; serve_feed
install_app "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage"
run_until "update $NEW downloaded and verified"
grep -q "installed $NEW on quit" "$WORK/run.log" || fail "no install on quit in the log"
installed_is "$SHA_NEW" || fail "the AppImage on disk is not $NEW"
[[ -x "$APP" ]] || fail "the new AppImage lost its executable bit"
grep -q "GET /stable.json?v=$OLD&os=linux&arch=x86_64&kind=appimage" "$WORK/http.log" || fail "the check did not ask the stable feed with version, OS, arch and kind"
ok "$OLD replaced itself with $NEW"

# 2
step "2 up to date: $NEW changes nothing"
run_until "update check: nothing new"
installed_is "$SHA_NEW" || fail "the AppImage changed"
ok "$NEW stays $NEW"

# 3
step "3 pulled: the feed goes back to $OLD without a rollback"
python3 "$HERE/feed.py" pull --feed "$WORK/feed" "$NEW" >/dev/null; serve_feed
run_until "update $OLD skipped: .*no rollback"
installed_is "$SHA_NEW" || fail "a downgrade happened without a rollback"
ok "an older version without a signed rollback is ignored"

# 4
step "4 rollback: a signed rollback sends $NEW back to $OLD"
fresh_feed
python3 "$HERE/feed.py" rollback --feed "$WORK/feed" --days 1 \
  --sign-cmd "$TAURI signer sign -f $WORK/key -p ''" "$NEW" >/dev/null
serve_feed
run_until "update $OLD downloaded and verified .*rollback"
installed_is "$SHA_OLD" || fail "the AppImage on disk is not $OLD"
ok "$NEW rolled back to $OLD"

# 5
step "5 relabelled: $NEW's file announced as a newer version"
python3 - "$WORK/release-$NEW.json" "$SERVE/stable.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
v = m["version"].split(".")
m["version"] = ".".join(v[:2] + [str(int(v[2]) + 1)])
json.dump(m, open(sys.argv[2], "w"))
PY
run_until "update check failed"
grep -qi "signed version\|version mismatch\|signed for" "$WORK/run.log" || { tail -5 "$WORK/run.log"; fail "failed, but not on the signed version"; }
installed_is "$SHA_OLD" || fail "a relabelled build was installed"
ok "a build announced under another version number is refused"

# 6
step "6 wrong signature: $NEW's file with $OLD's signature"
python3 - "$WORK/release-$NEW.json" "$WORK/release-$OLD.json" "$SERVE/stable.json" <<'PY'
import json, sys
new, old = json.load(open(sys.argv[1])), json.load(open(sys.argv[2]))
for k in new["platforms"]:
    new["platforms"][k]["signature"] = old["platforms"][k]["signature"]
json.dump(new, open(sys.argv[3], "w"))
PY
run_until "update check failed"
installed_is "$SHA_OLD" || fail "a file with the wrong signature was installed"
ok "a file whose signature does not match is refused"

# 7
step "7 other key: $NEW signed by a key Lake was not built to trust"
rm -rf "$WORK/dist-other"; mkdir -p "$WORK/dist-other"
cp "$WORK/dist-$NEW/Lake_${NEW}_amd64.AppImage" "$WORK/dist-other/"
python3 "$HERE/sign.py" sign --dir "$WORK/dist-other" --version "$NEW" --sign-cmd "$SIGN -f $WORK/other.key" >/dev/null
python3 "$HERE/sign.py" verify --dir "$WORK/dist-other" --version "$NEW" --pubkey "$(cat "$WORK/other.key.pub")" >/dev/null \
  || fail "the other key's signature should be valid for the other key"
python3 "$HERE/feed.py" manifest --version "$NEW" --dir "$WORK/dist-other" \
  --base-url "http://127.0.0.1:$PORT" --notes-file <(echo "- Not ours.") --out "$SERVE/stable.json" >/dev/null
run_until "update check failed"
grep -q "downloaded and verified" "$WORK/run.log" && fail "a build signed by another key passed verification"
installed_is "$SHA_OLD" || fail "a build signed by another key was installed"
ok "a build signed by any key but the release key is refused"

# point every download in a channel file at a shaped path of the test server
reshape() {  # reshape <slow|stall>
  python3 - "$WORK/release-$NEW.json" "$SERVE/stable.json" "$1" "$PORT" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
base = f"http://127.0.0.1:{sys.argv[4]}/"
for p in m["platforms"].values():
    p["url"] = p["url"].replace(base, base + sys.argv[3] + "/")
json.dump(m, open(sys.argv[2], "w"))
PY
}

# 8
SLOW="${E2E_SLOW_SECONDS:-40}"
step "8 slow link: the download takes $SLOW s and never stops"
reshape slow
started=$SECONDS
run_until "update $NEW downloaded and verified"
took=$((SECONDS - started))
(( took >= SLOW - 5 )) || fail "the slow download finished in $took s: the test server did not slow it"
grep -q "installed $NEW on quit" "$WORK/run.log" || fail "no install on quit after the slow download"
installed_is "$SHA_NEW" || fail "the AppImage on disk is not $NEW after the slow download"
ok "a download slower than any request timeout still arrives ($took s) and installs"

# 9
step "9 stalled: the download hangs after the first megabyte"
install_app "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage"
reshape stall
started=$SECONDS
run_until "update check failed"
took=$((SECONDS - started))
(( took >= 25 && took < 100 )) || fail "the stalled download was given up after $took s, not about 30"
grep -q "downloaded and verified" "$WORK/run.log" && fail "a stalled download passed verification"
installed_is "$SHA_OLD" || fail "something was installed from a stalled download"
ok "a download that hangs is given up after $took s of silence; nothing is installed"

# 10
step "10 restart: the Restart to update button installs $NEW and reopens Lake"
fresh_feed; serve_feed
install_app "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage"
echo '{"auto": true, "channel": "stable"}' > "$CONFIG/updates.json"
: > "$WORK/run.log"
env "${HOW[@]}" \
HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" XDG_DATA_HOME="$WORK/home/.local/share" \
LAKE_LIBRARY="$WORK/library" DBUS_SESSION_BUS_ADDRESS="$NO_BUS" \
WEBKIT_DISABLE_COMPOSITING_MODE=1 RUST_LOG="${E2E_RUST_LOG:-info}" \
  "$APP" >"$WORK/run.log" 2>&1 &
t=0
until grep -q "update $NEW downloaded and verified" "$WORK/run.log"; do
  sleep 1; t=$((t + 1)); (( t < 120 )) || fail "no download within 120 s"
done
sleep 1
# the button sits beside the status pill, top left (window 1180 wide, no window manager)
win="$(xdotool search --sync --name '^Lake$' | head -1)"
xdotool mousemove --window "$win" 262 23 click 1
t=0
until grep -q "installed $NEW; restarting" "$WORK/run.log"; do
  sleep 1; t=$((t + 1)); (( t < 30 )) || fail "the click did not install and restart"
done
installed_is "$SHA_NEW" || fail "the AppImage on disk is not $NEW after Restart"
# the reopened Lake has a window again; close it and wait for every Lake process to end
sleep 3
xdotool search --sync --name '^Lake$' >/dev/null
python3 "$HERE/e2e_close.py" Lake >/dev/null || fail "Lake did not reopen after Restart"
t=0
while pgrep -f "$APP" >/dev/null; do
  sleep 1; t=$((t + 1)); (( t < 60 )) || { pkill -f "$APP"; fail "the reopened Lake did not quit"; }
done
ok "Restart to update installed $NEW and reopened Lake"

printf '\n\033[32m%d checks passed\033[0m (work folder %s)\n' "$pass" "$WORK"
