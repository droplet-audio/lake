#!/usr/bin/env bash
# Start the built desktop binary on a virtual display for a few seconds and
# check that it stays up and logs no panic. Linux only; needs xvfb-run.
set -euo pipefail
BIN="${1:-target/release/lake-desktop}"
[ -x "$BIN" ] || { echo "no binary at $BIN"; exit 2; }
LOG="$(mktemp)"
export LAKE_LIBRARY="${LAKE_LIBRARY:-$(mktemp -d)/Lake}"
export WEBKIT_DISABLE_COMPOSITING_MODE=1
xvfb-run -a "$BIN" >"$LOG" 2>&1 &
PID=$!
sleep "${SMOKE_SECONDS:-8}"
if kill -0 "$PID" 2>/dev/null; then
  kill "$PID"; wait "$PID" 2>/dev/null || true
  if grep -qiE 'panicked|segmentation fault' "$LOG"; then echo "FAIL: panic in log"; cat "$LOG"; exit 1; fi
  echo "OK: app stayed up for ${SMOKE_SECONDS:-8}s (library $LAKE_LIBRARY)"
else
  echo "FAIL: app exited early"; cat "$LOG"; exit 1
fi
