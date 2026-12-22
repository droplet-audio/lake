#!/bin/bash
# Copies a few of your own Droplet clips from your Lake library into
# apps/ios/DemoClips, which is not in git, so the app's "Simulate a press"
# has something real to say. They go to your own phone and nowhere else.
#   copy-clips.sh [library folder, default ~/Lake] [how many, default 6]
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
library="${1:-$HOME/Lake}"
count="${2:-6}"
out="$here/DemoClips"
mkdir -p "$out"
rm -f "$out"/*.drp
n=0
# newest first; clips of 2 kB or less hold no speech
while IFS= read -r clip; do
    [ -n "$clip" ] || continue
    n=$((n + 1))
    cp "$clip" "$out/$(printf '%02d' "$n").drp"
    [ "$n" -ge "$count" ] && break
done < <(find "$library/droplet" -path '*/raw/*.drp' -size +2k -size -4000k -print0 2>/dev/null |
    xargs -0 ls -t 2>/dev/null || true)
echo "demo clips: $n copied from $library"
