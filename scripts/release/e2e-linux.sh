#!/usr/bin/env bash
# End-to-end test of Lake updating itself, with real builds, on Linux.
#
# Builds the committed HEAD twice as AppImages (OLD and NEW version numbers),
# signs them with a throwaway key, serves a feed made by feed.py on localhost,
# then runs the installed AppImage under a virtual display and checks what is on
# disk after each quit:
#
#   1 upgrade     OLD finds NEW, downloads and verifies it, installs it on quit
#   2 up to date  NEW finds NEW and changes nothing
#   3 pulled      the feed goes back to OLD without a rollback: NEW stays
#   4 rollback    a signed rollback for NEW: it goes back to OLD on quit
#   5 relabelled  a feed calling NEW's file "OLD+1": refused (signed version)
#   6 wrong sig   a feed pairing NEW's file with OLD's signature: refused
#   7 restart     OLD finds NEW; a click on "Restart to update" installs it and
#                 reopens Lake as NEW
#
#   scripts/release/e2e-linux.sh            (needs: pnpm install in apps/desktop,
#                                            Tauri's apt packages, xvfb, xdotool,
#                                            python-xlib)
# Takes about 10 minutes the first time (two release builds), less after.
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

if [[ -z "${DISPLAY:-}" ]]; then
  exec xvfb-run -a -s "-screen 0 1280x800x24" "$0" "$@"
fi

pass=0
ok() { pass=$((pass + 1)); printf '\033[32mPASS\033[0m %s\n' "$*"; }
fail() { printf '\033[31mFAIL\033[0m %s\n' "$*"; [[ -f "$WORK/run.log" ]] && tail -40 "$WORK/run.log"; exit 1; }
step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

[[ -x "$TAURI" ]] || fail "run 'pnpm install' in apps/desktop first"
mkdir -p "$WORK"
echo "work folder: $WORK"

# ---------- key and builds ----------
step "throwaway signing key"
[[ -f "$WORK/key" ]] || "$TAURI" signer generate --ci -p "" -w "$WORK/key" >/dev/null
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
  # shellcheck disable=SC2086  # $FEATURES may hold several cargo arguments
  (
    cd "$src/apps/desktop"
    LAKE_UPDATER_PUBKEY="$PUBKEY" \
    LAKE_UPDATE_URL="http://127.0.0.1:$PORT/{channel}.json?v={{current_version}}&os={{target}}&arch={{arch}}&kind={{bundle_type}}" \
    TAURI_SIGNING_PRIVATE_KEY="$(cat "$WORK/key")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
      "$TAURI" build --bundles appimage \
      --config '{"bundle":{"createUpdaterArtifacts":true},"plugins":{"updater":{"pubkey":"'"$PUBKEY"'","dangerousInsecureTransportProtocol":true}}}' \
      -- $FEATURES
  )
  mkdir -p "$WORK/dist-$v"
  local b="$CARGO_TARGET_DIR/release/bundle/appimage"
  cp "$b/Lake_${v}_amd64.AppImage" "$b/Lake_${v}_amd64.AppImage.sig" "$WORK/dist-$v/"
  git -C "$ROOT" worktree remove --force "$src"
}
build "$OLD"
build "$NEW"
sha() { sha256sum "$1" | cut -d' ' -f1; }
SHA_OLD="$(sha "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage")"
SHA_NEW="$(sha "$WORK/dist-$NEW/Lake_${NEW}_amd64.AppImage")"
[[ "$SHA_OLD" != "$SHA_NEW" ]] || fail "the two builds are identical"

step "signatures carry their version"
for v in "$OLD" "$NEW"; do
  base64 -d "$WORK/dist-$v/Lake_${v}_amd64.AppImage.sig" | grep -q "version:$v" || fail "$v's signature is not bound to $v"
done
ok "both signatures are bound to their version"

# ---------- feed server ----------
SERVE="$WORK/serve"
mkdir -p "$SERVE"
cp "$WORK/dist-$OLD/"*.AppImage "$WORK/dist-$NEW/"*.AppImage "$SERVE/"
(cd "$SERVE" && exec python3 -m http.server "$PORT" --bind 127.0.0.1 >"$WORK/http.log" 2>&1) &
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
install_app() { mkdir -p "$(dirname "$APP")"; cp "$1" "$APP"; chmod +x "$APP"; }

# run Lake until the log matches $1, then close its window and wait for it to quit
run_until() {
  local pattern="$1"
  mkdir -p "$CONFIG"
  echo '{"auto": true, "channel": "stable"}' > "$CONFIG/updates.json"   # a check is due at once
  : > "$WORK/run.log"
  HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" XDG_DATA_HOME="$WORK/home/.local/share" \
  LAKE_LIBRARY="$WORK/library" APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 \
  WEBKIT_DISABLE_COMPOSITING_MODE=1 RUST_LOG=info \
    "$APP" >"$WORK/run.log" 2>&1 &
  local pid=$!
  local t=0
  until grep -Eq "$pattern" "$WORK/run.log"; do
    sleep 1; t=$((t + 1))
    kill -0 "$pid" 2>/dev/null || fail "Lake exited before logging /$pattern/"
    (( t < 120 )) || { kill "$pid"; fail "no /$pattern/ within 120 s"; }
  done
  python3 "$HERE/e2e_close.py" Lake >/dev/null || { kill "$pid"; fail "could not close Lake's window"; }
  t=0
  while kill -0 "$pid" 2>/dev/null; do
    sleep 1; t=$((t + 1))
    (( t < 60 )) || { kill "$pid"; fail "Lake did not quit within 60 s of closing its window"; }
  done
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
step "7 restart: the Restart to update button installs $NEW and reopens Lake"
fresh_feed; serve_feed
install_app "$WORK/dist-$OLD/Lake_${OLD}_amd64.AppImage"
echo '{"auto": true, "channel": "stable"}' > "$CONFIG/updates.json"
: > "$WORK/run.log"
HOME="$WORK/home" XDG_CONFIG_HOME="$WORK/home/.config" XDG_DATA_HOME="$WORK/home/.local/share" \
LAKE_LIBRARY="$WORK/library" APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 \
WEBKIT_DISABLE_COMPOSITING_MODE=1 RUST_LOG=info \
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
