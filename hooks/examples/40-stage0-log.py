#!/usr/bin/env python3
"""Lake hook example (on-memory): Stage 0 measuring log.

Appends one row per new memory to <library>/stage0/log.csv: when it was
recorded, how long it is, its labels (joined with +), and where the button press falls
(Droplet clips only). scripts/droplet-stage0.py appends a "sync" row to the
same file at every sync, so the file answers "how often do testers sync, how
many memories, how long, what kind".

Install: copy into <library>/hooks/on-memory/ and make it executable.
Prints nothing, so it never changes the memory.
"""
import csv
import datetime as dt
import json
import os
import re
import subprocess
import sys

FIELDS = ["logged_at", "kind", "memory_id", "recorded_at", "time_estimated", "length_s",
          "labels", "press_s", "clips", "file"]


def droplet_info(m, source):
    """(recorded_at, estimated, press_s) from a Droplet file name
    ([~]<unix start>_<clip id>.flac, from droplet-stage0.py) and its tags."""
    name = (m.get("source") or {}).get("original_name") or ""
    hit = re.match(r"^(~?)(\d{9,})_\d+\.", name)
    recorded = estimated = press = ""
    if hit:
        recorded = dt.datetime.fromtimestamp(int(hit.group(2)), dt.timezone.utc).isoformat()
        estimated = "yes" if hit.group(1) else "no"
    if source and os.path.exists(source):
        try:
            r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format_tags",
                                "-of", "json", source], capture_output=True, text=True, timeout=20)
            tags = {k.upper(): v for k, v in json.loads(r.stdout or "{}").get("format", {})
                    .get("tags", {}).items()}
            if "DROPLET_PRESS_MS" in tags:
                press = f"{int(tags['DROPLET_PRESS_MS']) / 1000:.1f}"
        except (OSError, ValueError, subprocess.TimeoutExpired):
            pass  # no ffprobe or no tags: leave the press empty
    return recorded, estimated, press


def main():
    event = json.load(sys.stdin)
    m = event["memory"]
    recorded, estimated, press = droplet_info(m, event["files"].get("source"))
    if not recorded:
        recorded = m.get("started_at") or m.get("created_at") or ""
        estimated = "yes" if m.get("start_estimated") else ""
    path = os.path.join(event["library"], "stage0", "log.csv")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    new = not os.path.exists(path)
    with open(path, "a", newline="") as f:
        w = csv.DictWriter(f, fieldnames=FIELDS)
        if new:
            w.writeheader()
        w.writerow({
            "logged_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
            "kind": "memory",
            "memory_id": event["memory_id"],
            "recorded_at": recorded,
            "time_estimated": estimated,
            "length_s": f"{(m.get('duration_ms') or 0) / 1000:.1f}",
            "labels": "+".join(m.get("labels") or []),
            "press_s": press,
            "clips": "",
            "file": (m.get("source") or {}).get("original_name") or "",
        })


if __name__ == "__main__":
    main()
