#!/usr/bin/env bash
# Gathers your newest Droplet clips from your Lake library into a folder on the
# Desktop and shows it in Finder, ready to AirDrop to your iPhone for the iOS
# demo's "Simulate a press" (docs/IOS.md, "Your own clips"). It copies; your
# library is not changed, and nothing is sent anywhere.
#
# Run on the Mac:
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/feat/ready-ios-demo-for-testflight/scripts/bench/ios-demo-clips.sh)
# Then, in the Finder window that opens: select the files, right-click, Share,
# AirDrop, your iPhone; on the phone choose Droplet.
#   LIBRARY=...  another library folder (default ~/Lake)
#   COUNT=...    how many clips (default 6)
set -euo pipefail

LIBRARY="${LIBRARY:-${LAKE_LIBRARY:-$HOME/Lake}}"
COUNT="${COUNT:-6}"
OUT="${OUT:-$HOME/Desktop/Droplet demo clips}"

[ -d "$LIBRARY/droplet" ] || { echo "No Droplet clips in $LIBRARY (set LIBRARY=... if your library is elsewhere)."; exit 1; }
mkdir -p "$OUT"
rm -f "$OUT"/*.drp
n=0
# newest first; clips of 2 kB or less hold no speech, and very long ones take
# minutes to arrive at Bluetooth speed
while IFS= read -r clip; do
  [ -n "$clip" ] || continue
  n=$((n + 1))
  cp "$clip" "$OUT/$(printf '%02d' "$n")-$(basename "$clip")"
  [ "$n" -ge "$COUNT" ] && break
done < <(find "$LIBRARY/droplet" -path '*/raw/*.drp' -size +2k -size -4000k -print0 2>/dev/null |
  xargs -0 ls -t 2>/dev/null || true)

[ "$n" -gt 0 ] || { echo "No clip between 2 kB and 4 MB was found under $LIBRARY/droplet."; exit 1; }
echo "$n clips copied to: $OUT"
echo "Select them in the Finder window, right-click > Share > AirDrop > your iPhone, then choose Droplet on the phone."
command -v open >/dev/null && open "$OUT" || true
