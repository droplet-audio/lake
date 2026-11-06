#!/bin/sh
# Lake hook example (on-memory): create a note in Joplin through its local Data API.
# Needs: Joplin running with the Web Clipper service on, and JOPLIN_TOKEN set
# (Joplin > Settings > Web Clipper > Advanced options > Authorization token).
# Install: copy into ~/Lake/hooks/on-memory/ and make it executable.
set -e
[ -n "$JOPLIN_TOKEN" ] || { echo "JOPLIN_TOKEN is not set" >&2; exit 1; }
EVENT=$(cat)
MD=$(printf '%s' "$EVENT" | python3 -c 'import json,sys; print(json.load(sys.stdin)["files"]["memory_md"])')
TITLE=$(printf '%s' "$EVENT" | python3 -c 'import json,sys; print(json.load(sys.stdin)["memory"]["title"])')
python3 - "$MD" "$TITLE" <<'PY'
import json, sys, os, urllib.request
md, title = sys.argv[1], sys.argv[2]
body = open(md, encoding="utf-8").read()
payload = json.dumps({"title": title, "body": body}).encode()
req = urllib.request.Request(f"http://127.0.0.1:41184/notes?token={os.environ['JOPLIN_TOKEN']}", data=payload, headers={"Content-Type": "application/json"})
urllib.request.urlopen(req, timeout=10).read()
PY
printf '%s' '{"tags":["joplin"]}'
