#!/usr/bin/env python3
"""Lake hook example (on-memory): copy the finished note into another folder.

Install: copy into ~/Lake/hooks/on-memory/, make it executable, and set
LAKE_COPY_DIR in your environment (or edit DEST below).
"""
import json, os, shutil, sys

event = json.load(sys.stdin)
dest = os.environ.get("LAKE_COPY_DIR") or os.path.expanduser("~/Documents/Lake notes")
os.makedirs(dest, exist_ok=True)
src = event["files"]["memory_md"]
title = event["memory"]["title"] or event["memory_id"]
safe = "".join(c if c.isalnum() or c in " -_" else " " for c in title).strip()[:60]
shutil.copyfile(src, os.path.join(dest, f"{safe}.md"))
print(json.dumps({"properties": {"copied_to": dest}}))
