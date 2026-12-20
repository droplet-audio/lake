#!/usr/bin/env python3
"""Stage 0 bridge: Droplet -> Lake, until Lake syncs the device itself.

One run does a whole sync:

  1. runs droplet_sync.py (droplet-device repo, firmware/host/) to pull new
     clips over USB into <library>/droplet/pulled/ as <start>_<id>_L.opus and
     <start>_<id>_R.opus (one Ogg Opus file per microphone);
  2. joins each new pair into one two-channel file, <library>/droplet/joined/
     <start>_<id>.flac, left = L (MIC1, top), right = R (MIC2, bottom). Both
     channels are kept on disk; Lake averages them to mono only for
     transcription, and the stored copy (source.flac in the memory) stays
     stereo. The droplet_sync tags (clip id, start, boot stamp, and
     DROPLET_PRESS_MS, where the button press falls) are carried over;
  3. runs `lake import` on the joined files;
  4. appends a "sync" row to <library>/stage0/log.csv. The example hook
     hooks/examples/40-stage0-log.py appends one "memory" row per new memory.

The pulled Opus files and the joined FLAC files are kept, so a run can be
repeated: a pair already joined is not joined again, and a joined file is
imported once (<library>/droplet/imported.txt). Clips stay on the device;
delete them with `droplet_sync.py rm --pulled <library>/droplet/pulled` once
you trust the copies.

Usage:
  scripts/droplet-stage0.py [--library ~/Lake] [--droplet-sync PATH] [--lake lake]
                            [--no-pull] [--no-import] [-- extra droplet_sync args]

Needs python3, ffmpeg on PATH, and the droplet_sync.py requirements
(firmware/host/requirements.txt). droplet_sync.py is found from
--droplet-sync, $DROPLET_SYNC, or ../droplet-device/firmware/host/ next to
this repo.
"""
import argparse
import csv
import datetime as dt
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PAIR = re.compile(r"^(~?\d+_\d+)_L\.opus$")   # droplet_sync base names: [~]<start>_<id>
LOG_FIELDS = ["logged_at", "kind", "memory_id", "recorded_at", "time_estimated", "length_s",
              "category", "press_s", "clips", "file"]


def log(msg):
    print(f"stage0: {msg}", file=sys.stderr)


def find_droplet_sync(arg):
    for p in (arg, os.environ.get("DROPLET_SYNC"),
              os.path.join(HERE, "..", "..", "droplet-device", "firmware", "host",
                           "droplet_sync.py")):
        if p and os.path.isfile(p):
            return os.path.abspath(p)
    sys.exit("stage0: droplet_sync.py not found: pass --droplet-sync or set DROPLET_SYNC")


def default_library():
    return os.environ.get("LAKE_LIBRARY") or os.path.expanduser("~/Lake")


def pairs(pulled):
    """Base names with both a finished _L and _R file (".partial" files are
    incomplete pulls and never match)."""
    names = set(os.listdir(pulled)) if os.path.isdir(pulled) else set()
    out = []
    for n in sorted(names):
        m = PAIR.match(n)
        if m and f"{m.group(1)}_R.opus" in names:
            out.append(m.group(1))
    return out


def join(pulled, base, joined):
    """<base>_L.opus + <base>_R.opus -> <joined>/<base>.flac (2 channels)."""
    dst = os.path.join(joined, base + ".flac")
    if os.path.exists(dst):
        return dst, False
    tmp = dst + ".tmp.flac"
    cmd = ["ffmpeg", "-v", "error", "-y",
           "-i", os.path.join(pulled, base + "_L.opus"),
           "-i", os.path.join(pulled, base + "_R.opus"),
           # FL = L, FR = R; the mics are 16 kHz, so nothing is lost at 16 kHz
           "-filter_complex", "[0:a][1:a]join=inputs=2:channel_layout=stereo:map=0.0-FL|1.0-FR",
           "-ar", "16000", "-sample_fmt", "s16",
           "-map_metadata", "0:s:0", "-metadata", "DROPLET_CHANNEL=L+R (left MIC1 top, right MIC2 bottom)",
           "-c:a", "flac", tmp]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        if os.path.exists(tmp):
            os.remove(tmp)
        raise RuntimeError(f"ffmpeg join {base}: {r.stderr.strip()}")
    os.replace(tmp, dst)
    return dst, True


def read_set(path):
    if not os.path.exists(path):
        return set()
    with open(path) as f:
        return {line.strip() for line in f if line.strip()}


def append_log(library, row):
    path = os.path.join(library, "stage0", "log.csv")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    new = not os.path.exists(path)
    with open(path, "a", newline="") as f:
        w = csv.DictWriter(f, fieldnames=LOG_FIELDS)
        if new:
            w.writeheader()
        w.writerow({k: row.get(k, "") for k in LOG_FIELDS})


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--library", default=default_library(), help="Lake library (default ~/Lake)")
    ap.add_argument("--droplet-sync", help="path to droplet_sync.py")
    ap.add_argument("--lake", default=os.environ.get("LAKE_BIN", "lake"), help="lake CLI binary")
    ap.add_argument("--no-pull", action="store_true", help="skip the USB pull (join + import only)")
    ap.add_argument("--no-import", action="store_true", help="pull and join only")
    ap.add_argument("sync_args", nargs="*", help="after --: extra droplet_sync.py global args")
    a = ap.parse_args(argv)

    if not shutil.which("ffmpeg"):
        sys.exit("stage0: ffmpeg not found on PATH")
    lib = os.path.abspath(os.path.expanduser(a.library))
    pulled = os.path.join(lib, "droplet", "pulled")
    joined = os.path.join(lib, "droplet", "joined")
    done_path = os.path.join(lib, "droplet", "imported.txt")
    os.makedirs(pulled, exist_ok=True)
    os.makedirs(joined, exist_ok=True)

    before = set(pairs(pulled))
    if not a.no_pull:
        ds = find_droplet_sync(a.droplet_sync)
        r = subprocess.run([sys.executable, ds, *a.sync_args, "pull", pulled])
        if r.returncode != 0:
            log(f"droplet_sync.py exited {r.returncode}; joining what was pulled")
    new_pairs = [b for b in pairs(pulled) if b not in before]

    files = []
    for base in pairs(pulled):
        try:
            dst, made = join(pulled, base, joined)
        except RuntimeError as e:
            log(str(e))
            continue
        if made:
            log(f"joined {base}.flac")
        files.append(dst)

    done = read_set(done_path)
    todo = [f for f in files if os.path.basename(f) not in done]
    imported = 0
    if not a.no_import:
        # one file per `lake import`, marked as soon as it succeeds, so a
        # failure is retried next run without importing the others twice
        for p in todo:
            r = subprocess.run([a.lake, "--library", lib, "import", p])
            if r.returncode != 0:
                log(f"lake import {os.path.basename(p)} exited {r.returncode}; retried next run")
                continue
            with open(done_path, "a") as f:
                f.write(os.path.basename(p) + "\n")
            imported += 1

    append_log(lib, {"logged_at": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
                     "kind": "sync", "clips": len(new_pairs),
                     "file": f"pulled {len(new_pairs)}, imported {imported}, {len(files)} joined in total"})
    log(f"{len(new_pairs)} new clip(s), {imported} imported; log: {os.path.join(lib, 'stage0', 'log.csv')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
