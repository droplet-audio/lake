"""Evaluation set for speaker labels: AMI far-field meetings and VoxConverse.

Reads the parquet files of diarizers-community/ami (sdm, test) and
diarizers-community/voxconverse (dev) from $BENCH/data and writes
$BENCH/set/<name>.wav (16 kHz mono) with <name>.rttm (the reference turns):

- AMI: two 5-minute windows (5 to 10 min and 15 to 20 min) of each meeting
- VoxConverse: every dev file of at most 8 minutes
- short: 12 s and 25 s windows of the AMI meetings in which at least two
  people talk for 2 s or more each (what a quick Droplet clip looks like)
- solo: 12 s and 25 s windows in which one person talks for 3 s or more and
  nobody else for more than 0.3 s in all (a note to self; any second voice
  found is one voice split in two)

$BENCH/set/offsets.tsv keeps where in its meeting each short and solo clip
starts (recognise.py needs it).
"""
import glob, io, os, sys
import numpy as np, pyarrow.parquet as pq, soundfile as sf

BENCH = os.environ.get("BENCH", os.path.expanduser("~/.cache/lake-speakers-bench"))
OUT = os.path.join(BENCH, "set")
os.makedirs(OUT, exist_ok=True)
R = 16000


def rows(pattern):
    for path in sorted(glob.glob(os.path.join(BENCH, "data", pattern))):
        f = pq.ParquetFile(path)
        for g in range(f.num_row_groups):
            for row in f.read_row_group(g).to_pylist():
                x, sr = sf.read(io.BytesIO(row["audio"]["bytes"]), dtype="float32")
                if x.ndim > 1:
                    x = x.mean(1)
                assert sr == R, sr
                turns = sorted(zip(row["timestamps_start"], row["timestamps_end"], row["speakers"]))
                yield x, turns


def write(name, x, turns, a, b):
    """The window a..b seconds of x, with the turns clipped to it."""
    sf.write(os.path.join(OUT, name + ".wav"), x[int(a * R):int(b * R)], R, subtype="PCM_16")
    with open(os.path.join(OUT, name + ".rttm"), "w") as f:
        for s, e, who in turns:
            s, e = max(s, a) - a, min(e, b) - a
            if e - s > 0:
                f.write(f"SPEAKER {name} 1 {s:.3f} {e - s:.3f} <NA> <NA> {who} <NA> <NA>\n")


def talk(turns, a, b):
    t = {}
    for s, e, who in turns:
        d = min(e, b) - max(s, a)
        if d > 0:
            t[who] = t.get(who, 0.0) + d
    return t


n = 0
offsets = open(os.path.join(OUT, "offsets.tsv"), "w")
for i, (x, turns) in enumerate(rows("ami-test-*.parquet")):
    dur = len(x) / R
    for j, a in enumerate((300, 900)):
        if a + 300 <= dur:
            write(f"ami{i:02d}_{j}", x, turns, a, a + 300)
            n += 1
    # short clips: every 2 minutes, kept when two people really talk in it
    for length in (12, 25):
        for k, a in enumerate(range(120, int(dur) - length, 120)):
            t = talk(turns, a, a + length)
            if sum(1 for v in t.values() if v >= 2.0) >= 2:
                write(f"short{length}_{i:02d}_{k:02d}", x, turns, a, a + length)
                offsets.write(f"short{length}_{i:02d}_{k:02d}\t{a}\t{a + length}\n")
                n += 1
        # one person alone: up to 8 per meeting, not overlapping
        k, a = 0, 60
        while a < dur - length and k < 8:
            v = sorted(talk(turns, a, a + length).values(), reverse=True)
            if v and v[0] >= 3.0 and sum(v[1:]) <= 0.3:
                write(f"solo{length}_{i:02d}_{k:02d}", x, turns, a, a + length)
                offsets.write(f"solo{length}_{i:02d}_{k:02d}\t{a}\t{a + length}\n")
                k += 1
                n += 1
                a += length * 2
            else:
                a += 3
for i, (x, turns) in enumerate(rows("vox-dev-*.parquet")):
    if len(x) / R <= 480:
        write(f"vox{i:03d}", x, turns, 0, len(x) / R)
        n += 1
offsets.close()
print(n, "files in", OUT)
