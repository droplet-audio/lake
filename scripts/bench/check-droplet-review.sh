#!/usr/bin/env bash
# One run on the Mac with the Droplet (board 1) on USB-C. Checks the review
# fixes on real hardware: firmware 0.5.1 (droplet-device PR 7) and Lake's
# clip sync (lake PR 10).
#
#   1  installs firmware 0.5.1 over USB-C (skipped if it is already on)
#   2  you make two clips with the button (the script waits and sees them)
#   3  Lake opens from the PR branch and syncs them by itself
#   4  the script checks every copy on disk against its checksum, checks the
#      clips are gone from the Droplet, and that no sample is clipped
#   5  restarts the Droplet and checks the next clip number goes on counting
#   6  prints one PASS / FAIL table to paste back
#
# Paste into Terminal:
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/claude-review-droplet-tab/scripts/bench/check-droplet-review.sh)
#
# Override with REPO=... LAKE=... NCS_DIR=... LIBRARY=... if yours differ.
# FORCE=1 reinstalls the firmware even if 0.5.1 is on.
set -uo pipefail

REPO="${REPO:-$HOME/Projects/droplet/droplet-device}"
LAKE="${LAKE:-$HOME/Projects/droplet/lake}"
NCS_DIR="${NCS_DIR:-/opt/nordic/ncs/v3.0.2}"
LIBRARY="${LIBRARY:-${LAKE_LIBRARY:-$HOME/Lake}}"
FW_BRANCH="${FW_BRANCH:-claude-review-firmware}"
LAKE_BRANCH="${LAKE_BRANCH:-claude-review-droplet-tab}"
WANT_FW="${WANT_FW:-0.5.1}"
BUILD=/tmp/droplet-build-review
# DS: the Droplet host tool (DS_EXTRA is for testing this script against the simulator)
ds() { (cd "$REPO" && python3 firmware/host/droplet_sync.py ${DS_EXTRA:-} "$@"); }

RESULTS=()
note() { RESULTS+=("$1|$2|$3"); printf '   %s  %s%s\n' "$1" "$2" "${3:+  ($3)}"; }
say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
fail() { printf '\n\033[31mSTOPPED: %s\033[0m\n' "$*"; summary; exit 1; }
ask()  { local a; printf '\n\033[1m?? %s [y/n] \033[0m' "$1" >/dev/tty; read -r a </dev/tty; [[ "$a" == y* || "$a" == Y* ]]; }
summary() {
  [ ${#RESULTS[@]} -gt 0 ] || return 0
  printf '\n\033[1m== Result (paste this back)\033[0m\n'
  local r; for r in "${RESULTS[@]}"; do IFS='|' read -r s t d <<<"$r"; printf '%-5s %s%s\n' "$s" "$t" "${d:+  ($d)}"; done
  [ -z "${SYNCLOG:-}" ] || printf '\nWhat Lake logged about the sync:\n%s\n' "$SYNCLOG"
}

# numbers of the finished clips on the Droplet (not the one being recorded)
clips() { ds --no-time-sync list 2>/dev/null | awk '$1 ~ /^[0-9]+$/ && $2 ~ /^[0-9][0-9][0-9][0-9]-/ && $0 !~ /open/ { print $1 }'; }
max_id() { ds --no-time-sync list 2>/dev/null | awk '$1 ~ /^[0-9]+$/ && $2 ~ /^[0-9][0-9][0-9][0-9]-/ { if ($1 > m) m = $1 } END { print m + 0 }'; }
fw_version() { ds --no-time-sync status 2>/dev/null | sed -n 's/^firmware \([0-9.]*\).*/\1/p'; }
# waits until the highest clip number on the Droplet is above $1 and that clip is finished
wait_new_clip() {
  local before=$1 i id
  for i in $(seq 1 90); do
    id=$(clips | awk -v b="$before" '$1 > b { print $1 }' | tail -1)
    [ -n "$id" ] && { echo "$id"; return 0; }
    sleep 1
  done
  return 1
}

[ -d "$REPO/.git" ] || fail "no droplet-device clone at $REPO (set REPO=...)"
command -v cargo >/dev/null || fail "Rust is not installed (https://rustup.rs)"
command -v pnpm  >/dev/null || fail "pnpm is not installed: run  npm install -g pnpm"

say "1/6 Firmware on the Droplet"
FWV=$(fw_version)
[ -n "$FWV" ] || fail "no answer from the Droplet over USB: is it plugged in and on? Close Lake if it is open."
echo "   firmware $FWV"
if [[ "$FWV" != "$WANT_FW" || -n "${FORCE:-}" ]]; then
  echo "   building and installing $WANT_FW, preroll ring in the PSRAM (a few minutes)"
  PATH="$(echo "$PATH" | tr ':' '\n' | grep /opt/nordic | paste -sd: -):$PATH"; export PATH; hash -r
  command -v west >/dev/null || fail "west not found: is the nRF Connect toolchain installed under /opt/nordic?"
  [ -z "$(cd "$REPO" && git status --porcelain)" ] || fail "uncommitted changes in $REPO; commit or stash them first"
  (cd "$REPO" && git fetch -q origin "$FW_BRANCH" && git checkout -q -B "$FW_BRANCH" FETCH_HEAD) || fail "could not get branch $FW_BRANCH"
  FW="$REPO/firmware"
  (cd "$NCS_DIR" && west build -p always -b droplet/nrf5340/cpuapp -d "$BUILD" "$FW/droplet" -- \
      -DBOARD_ROOT="$FW" "-DZEPHYR_EXTRA_MODULES=$FW/modules/opus;$FW/modules/droplet_boot" \
      -DCONFIG_DROPLET_PREROLL_PSRAM=y) >/tmp/droplet-build.log 2>&1 \
    || { tail -30 /tmp/droplet-build.log; fail "build failed, full log in /tmp/droplet-build.log"; }
  ds flash "$BUILD/droplet/zephyr/zephyr.signed.bin" || fail "the update over USB failed"
  sleep 4
  FWV=$(fw_version)
fi
if [ "$FWV" = "$WANT_FW" ]; then note PASS "firmware $WANT_FW runs" ""; else note FAIL "firmware $WANT_FW runs" "it reports '$FWV'"; fi

say "2/6 Make two clips"
HAVE=($(clips))
if [ ${#HAVE[@]} -ge 2 ] && [ -z "${NEW_CLIPS:-}" ]; then
  C1=${HAVE[$((${#HAVE[@]} - 2))]}; C2=${HAVE[$((${#HAVE[@]} - 1))]}
  echo "   ${#HAVE[@]} finished clips are already on the Droplet: using clips $C1 and $C2 (NEW_CLIPS=1 makes new ones)"
  note PASS "clip numbers count up" "already on the Droplet: $C1, $C2"
else
  BEFORE=$(max_id)
  echo "   Highest clip number on the Droplet now: $BEFORE"
  printf '   \033[1mDouble-click the button\033[0m and say a sentence first if you like. Waiting for the clip...\n'
  C1=$(wait_new_clip "$BEFORE") || fail "no new clip appeared in 90 s (is the preroll on? the default double click saves it)"
  echo "   clip $C1 saved"
  printf '   Now the knock test. \033[1mClick once\033[0m to start recording, say a few words, \033[1mtap the case hard\033[0m\n   with a fingernail three times, then \033[1mclick once\033[0m to stop. Waiting...\n'
  C2=$(wait_new_clip "$C1") || fail "no second clip appeared in 90 s"
  echo "   clip $C2 saved"
  if [ "$C2" -gt "$C1" ] && [ "$C1" -gt "$BEFORE" ]; then note PASS "clip numbers count up" "$BEFORE, $C1, $C2"; else note FAIL "clip numbers count up" "$BEFORE, $C1, $C2"; fi
fi
ON_DEVICE=$(clips | wc -l | tr -d ' ')

say "3/6 Lake from the PR branch"
if [ ! -d "$LAKE/.git" ]; then mkdir -p "$(dirname "$LAKE")"; git clone -q https://github.com/droplet-audio/lake "$LAKE" || fail "could not clone Lake"; fi
[ -z "$(cd "$LAKE" && git status --porcelain)" ] || fail "uncommitted changes in $LAKE; commit or stash them first"
(cd "$LAKE" && git fetch -q origin "$LAKE_BRANCH" && git checkout -q -B "$LAKE_BRANCH" FETCH_HEAD) || fail "could not get branch $LAKE_BRANCH"
MARK=$(mktemp); touch "$MARK"
cat <<EOF
   Lake opens next (the first build takes several minutes). It syncs the
   $ON_DEVICE clip(s) on the Droplet by itself. In Lake:
     a) wait until the new memories appear in the timeline (give it a minute). Their date and time
        should be when you made them (a minute ago), not "now".
     b) open the first one, press play, and after a few seconds click a word in
        the middle of the transcript. Watch whether the highlighted word is the
        one you hear.
     c) open the knock clip and listen to the taps: sharp, not crunchy.
     d) Droplet tab: the clips list should be empty (they were deleted after
        the copy was checked).
   Then quit Lake (Cmd-Q). This script carries on by itself.
EOF
echo "   installing the front end packages..."
(cd "$LAKE/apps/desktop" && pnpm install >/tmp/lake-pnpm.log 2>&1) \
  || { tail -20 /tmp/lake-pnpm.log; fail "pnpm install failed, full log in /tmp/lake-pnpm.log"; }
echo "   building Lake; the build output follows so you can see it move:"
(cd "$LAKE/apps/desktop" && LAKE_LIBRARY="$LIBRARY" pnpm tauri dev 2>&1 | tee /tmp/lake-dev.log) \
  || fail "Lake did not start or exited with an error (the lines above say why; full log in /tmp/lake-dev.log)"

say "4/6 Check what Lake wrote"
SERIAL_DIRS=()
while IFS= read -r d; do SERIAL_DIRS+=("$d"); done < <(find "$LIBRARY/droplet" -mindepth 1 -maxdepth 1 -type d ! -name raw 2>/dev/null)
NOTES=()
for d in "${SERIAL_DIRS[@]:-}"; do
  [ -n "$d" ] || continue
  while IFS= read -r n; do NOTES+=("$n"); done < <(find "$d" -maxdepth 1 -name '*.clip.json' -newer "$MARK" 2>/dev/null)
done
if [ ${#NOTES[@]} -ge 2 ]; then note PASS "Lake copied the new clips" "${#NOTES[@]} clip notes"; else note FAIL "Lake copied the new clips" "${#NOTES[@]} new clip notes under $LIBRARY/droplet"; fi
SYNCLOG=$(sed $'s/\x1b\\[[0-9;]*m//g' /tmp/lake-dev.log 2>/dev/null | grep 'droplet sync' | tail -12)
[ -n "$SYNCLOG" ] || SYNCLOG="(Lake logged nothing about a sync)"
[ -f "$LIBRARY/lake.toml" ] && SYNCLOG="$SYNCLOG
lake.toml: $(grep -E 'auto_sync|delete_after_sync' "$LIBRARY/lake.toml" | tr '\n' ' ')"
BAD=0; CLIPPED=0; PEAK_WORST="-inf"
for n in "${NOTES[@]:-}"; do
  [ -n "$n" ] || continue
  dir=$(dirname "$n"); flac="${n%.clip.json}.flac"
  raw=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["raw"])' "$n")
  want=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["raw_sha256"])' "$n")
  have=$(shasum -a 256 "$dir/$raw" 2>/dev/null | awk '{print $1}')
  if [ "$want" != "$have" ] || [ ! -s "$flac" ]; then BAD=$((BAD + 1)); echo "   MISMATCH: $n"; fi
  if command -v ffmpeg >/dev/null; then
    pk=$(ffmpeg -hide_banner -nostats -i "$flac" -af volumedetect -f null - 2>&1 | sed -n 's/.*max_volume: \(-*[0-9.]*\) dB.*/\1/p')
    [ -n "$pk" ] && { echo "   $(basename "$flac"): peak $pk dBFS"; PEAK_WORST="$pk"; awk -v p="$pk" 'BEGIN { exit !(p > -0.9) }' && CLIPPED=$((CLIPPED + 1)); }
  fi
done
if [ ${#NOTES[@]} -gt 0 ] && [ "$BAD" -eq 0 ]; then note PASS "every copy matches its checksum" "raw bytes + FLAC present"; else note FAIL "every copy matches its checksum" "$BAD bad"; fi
if command -v ffmpeg >/dev/null; then
  if [ "$CLIPPED" -eq 0 ]; then note PASS "no clip reaches full scale" "limit is -1 dBFS"; else note FAIL "no clip reaches full scale" "$CLIPPED above -0.9 dBFS"; fi
else
  note SKIP "no clip reaches full scale" "ffmpeg not installed: brew install ffmpeg"
fi
LEFT=$(clips | awk -v a="$C1" -v b="$C2" '$1 == a || $1 == b' | wc -l | tr -d ' ')
if [ "$LEFT" -eq 0 ]; then note PASS "synced clips were removed from the Droplet" ""; else note FAIL "synced clips were removed from the Droplet" "$LEFT of the two still there (is 'delete after sync' on?)"; fi
if ask "Did the new memories show the time you recorded them (not the sync time)?"; then note PASS "memories dated by recording time" "your eyes"; else note FAIL "memories dated by recording time" "your eyes"; fi
if ask "Did the highlighted word match what you heard, also after clicking into the middle?"; then note PASS "transcript highlight follows the audio" "your eyes"; else note FAIL "transcript highlight follows the audio" "your eyes"; fi
if ask "Did the taps on the case sound sharp (not crunchy or distorted)?"; then note PASS "knocks are not clipped" "your ears"; else note FAIL "knocks are not clipped" "your ears"; fi

say "5/6 Restart the Droplet: the next clip number must go on counting"
ds --no-time-sync reset >/dev/null 2>&1 || true
echo "   restarting..."
for i in $(seq 1 30); do sleep 1; [ -n "$(fw_version)" ] && break; done
[ -n "$(fw_version)" ] || fail "the Droplet did not come back after the restart (click its button once if the light is off)"
B3=$(max_id)
printf '   \033[1mDouble-click the button\033[0m once more. Waiting for the clip...\n'
C3=$(wait_new_clip "$B3") || fail "no new clip appeared in 90 s"
if [ "$C3" -gt "$C2" ]; then note PASS "clip numbers go on after a sync and a restart" "$C2 then $C3"; else note FAIL "clip numbers go on after a sync and a restart" "$C2 then $C3"; fi

say "6/6 Done"
echo "   Clip $C3 is still on the Droplet; Lake picks it up at the next sync."
rm -f "$MARK"
summary
