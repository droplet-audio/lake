#!/usr/bin/env bash
# Read-only: lists what Lake holds from the Droplet and what is still on the
# Droplet, so every clip number can be accounted for. Changes nothing.
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/claude-review-droplet-tab/scripts/bench/where-are-my-clips.sh)
set -uo pipefail
REPO="${REPO:-$HOME/Projects/droplet/droplet-device}"
LIBRARY="${LIBRARY:-${LAKE_LIBRARY:-$HOME/Lake}}"
echo "== paste everything below back"
echo "-- Lake programs running now"
pgrep -fl -i 'lake' | grep -v -e where-are-my-clips -e pgrep | sed "s|$HOME|~|g" || echo "(none)"
for d in "$LIBRARY/droplet" "$LIBRARY"/droplet/*/; do
  [ -f "$d/synced.txt" ] || continue
  echo "-- $(echo "$d" | sed "s|$HOME|~|")"
  echo "synced.txt (last 12; v2 lines are: start, clip number, bytes, boot id, boot ms):"
  tail -12 "$d/synced.txt"
  echo "raw copies (last 12):"
  ls -lT "$d/raw" 2>/dev/null | tail -12 | awk '{print $5, $6, $7, $8, $9, $10}'
  echo "clip notes (last 12):"
  for n in $(ls -tr "$d"/*.clip.json 2>/dev/null | tail -12 | tr ' ' '?'); do
    python3 -c 'import json,sys,os; j=json.load(open(sys.argv[1])); print(" clip", j.get("clip_id"), "start", j.get("start_unix"), "boot", j.get("boot_id"), j.get("boot_ms"), "|", os.path.basename(sys.argv[1]))' "$n" 2>/dev/null
  done
done
echo "-- on the Droplet now"
(cd "$REPO" && python3 firmware/host/droplet_sync.py --no-time-sync list 2>&1 | tail -15)
(cd "$REPO" && python3 firmware/host/droplet_sync.py --no-time-sync status 2>&1 | head -12)
