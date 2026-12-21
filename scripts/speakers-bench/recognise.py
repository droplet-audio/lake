"""How often Lake names a known person in a short clip, and a stranger.

  recognise.py

The voice book: every person of every AMI test meeting, taught from the
5-minute windows of the evaluation set (ami<i>_0 and _1) as `lake name` would
(each diarized voice that is at least 80 % one person and 8 s long teaches
that person). The clips: the short and solo sets, minus those cut from a
window the book was taught from. Each clip speaker that is at least 75 % one
person and 1 s long is tried twice: with that person in the book (named
right, named wrong or left unnamed) and with that person taken out (a
stranger: any name is wrong).

Prints and turns come from `lake speakers --json`; the rule is Lake's
`speakers::match_threshold` and `recognise`, mirrored below, next to the
fixed 0.55 it replaced.
"""
import glob, json, math, os, subprocess, sys

BENCH = os.environ.get("BENCH", os.path.expanduser("~/.cache/lake-speakers-bench"))
LAKE = os.environ.get("LAKE_BIN", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../target/release/lake"))
LIB, SET = os.path.join(BENCH, "library"), os.path.join(BENCH, "set")
WINDOWS = ((300, 600), (900, 1200))
# crates/lake-core/src/speakers.rs
PRINT_HALF_S, MATCH_SHARE, MATCH_FLOOR, MATCH_THRESHOLD, MATCH_MARGIN = 3.3, 0.62, 0.40, 0.55, 0.05
MATCH_FLOOR_PER_DOUBLING = 0.035


def reliability(s):
    return s / (s + PRINT_HALF_S)


def match_threshold(a, b, known):
    floor = min(MATCH_FLOOR + MATCH_FLOOR_PER_DOUBLING * math.log2(max(known, 2) / 2), MATCH_THRESHOLD)
    return min(max(MATCH_SHARE * math.sqrt(reliability(a) * reliability(b)), floor), MATCH_THRESHOLD)


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def unit(v):
    n = math.sqrt(dot(v, v)) or 1.0
    return [x / n for x in v]


def voices(name):
    """Lake's speakers of one file, each with the person who mostly talks in its turns."""
    wav = os.path.join(SET, name + ".wav")
    out = subprocess.run([LAKE, "--library", LIB, "--json", "speakers", wav], check=True, capture_output=True, text=True).stdout
    sp = json.loads(out)
    ref = [(float(p[3]), float(p[3]) + float(p[4]), p[7]) for p in (l.split() for l in open(wav[:-4] + ".rttm")) if len(p) >= 8]
    found = []
    for v, s in enumerate(sp["speakers"]):
        mine = [(t["start_ms"] / 1000, t["end_ms"] / 1000) for t in sp["turns"] if t["voice"] == v]
        total = sum(b - a for a, b in mine)
        share = {}
        for a, b in mine:
            for ra, rb, who in ref:
                d = min(b, rb) - max(a, ra)
                if d > 0:
                    share[who] = share.get(who, 0.0) + d
        if share and total > 0:
            who = max(share, key=share.get)
            found.append({"who": who, "purity": share[who] / total, "talk": total, "print": unit(s["print"]), "seconds": s.get("print_s") or total})
    return found


offsets = {n: (float(a), float(b)) for n, a, b in (l.split("\t") for l in open(os.path.join(SET, "offsets.tsv")))}
taught, clips = {}, []  # (meeting, window) -> voices; clip speakers
for i in range(16):
    for j in range(2):
        if os.path.exists(os.path.join(SET, f"ami{i:02d}_{j}.wav")):
            taught[(i, j)] = [v for v in voices(f"ami{i:02d}_{j}") if v["purity"] >= 0.8 and v["talk"] >= 8]
    for wav in sorted(glob.glob(os.path.join(SET, f"s*_{i:02d}_*.wav"))):
        name = os.path.basename(wav)[:-4]
        clips += [dict(v, meeting=i, span=offsets[name]) for v in voices(name) if v["purity"] >= 0.75 and v["talk"] >= 1.0]
    print(f"meeting {i + 1} of 16", file=sys.stderr)


def book(clip, without=None):
    """One entry per person, as voices.json: prints weighed by how settled they are, seconds added up."""
    people = {}
    for (i, j), vs in sorted(taught.items()):
        a, b = WINDOWS[j]
        if i == clip["meeting"] and not (clip["span"][1] <= a - 5 or clip["span"][0] >= b + 5):
            continue
        for v in vs:
            if v["who"] != without:
                people.setdefault(v["who"], []).append(v)
    out = []
    for who, vs in people.items():
        mean = [sum(reliability(v["seconds"]) * v["print"][d] for v in vs) for d in range(len(vs[0]["print"]))]
        out.append((who, unit(mean), sum(v["seconds"] for v in vs)))
    return out


def name(clip, people, fixed):
    sims = sorted(((dot(p, clip["print"]), who, s) for who, p, s in people), reverse=True)
    if not sims:
        return None
    best, who, s = sims[0]
    second = sims[1][0] if len(sims) > 1 else -1.0
    need = MATCH_THRESHOLD if fixed else match_threshold(clip["seconds"], s, len(people))
    return who if best >= need and best - second >= MATCH_MARGIN else None


print("speech in the clip speaker's print | rule | known people: named right, named wrong, unnamed | strangers named")
for lo, hi in ((0, 2.5), (2.5, 5), (5, 10), (10, 1e9), (0, 1e9)):
    for fixed in (True, False):
        right = wrong = unnamed = known = strangers = named = 0
        for c in clips:
            if not lo <= c["seconds"] < hi:
                continue
            full = book(c)
            if any(who == c["who"] for who, _, _ in full):
                known += 1
                got = name(c, full, fixed)
                right += got == c["who"]
                wrong += got is not None and got != c["who"]
                unnamed += got is None
            rest = book(c, without=c["who"])
            if rest:
                strangers += 1
                named += name(c, rest, fixed) is not None
        span = "all" if lo == 0 and hi > 1e8 else f"{lo} to {hi} s" if hi < 1e8 else f"{lo} s and more"
        rule = "fixed 0.55" if fixed else "by seconds"
        print(f"{span:14s} {rule:10s} {known:4d} known: {100 * right / max(known, 1):5.1f} % right {100 * wrong / max(known, 1):4.1f} % wrong {100 * unnamed / max(known, 1):5.1f} % unnamed | {strangers:4d} strangers: {100 * named / max(strangers, 1):4.1f} % named")
