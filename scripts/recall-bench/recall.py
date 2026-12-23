"""Recall benchmark: does a search find the moment again, and the detail said in it?

  recall.py SET [SET ...]        SET = a folder prepare.py made, or one of your own
  recall.py --misses 20 SET      also print up to 20 failed searches of each kind
  recall.py --part tune SET      only the searches to tune a search on (held-out: the rest)
  LAKE_BIN=/path/to/lake recall.py SET

A set is a folder with clips/ (audio), reference.json (the human transcript of
each clip, with times) and questions.json (hand-written searches); either JSON
file may be missing. docs/RECALL.md has the formats and what the numbers mean.

Every clip goes through `lake import` into SET/library and every search
through `lake search --json`, one process each. Nothing here reads Lake's
files or links its code, so any build can be measured against any other.
Searches are scored against the human transcript, never against what the
recogniser wrote.

Results: the printed tables and SET/results-<label>.json (results-<label>-<part>.json for a part).
"""
import argparse, collections, concurrent.futures, hashlib, json, math, os, random, re, subprocess, time

HERE = os.path.dirname(os.path.abspath(__file__))
LAKE = os.environ.get("LAKE_BIN", os.path.join(HERE, "../../target/release/lake"))
MOMENT = 14.0  # seconds of talk a rule-made search is about
LEAD, HEAR = 3.0, 30.0  # a detail counts as found when it is said from 3 s before to 30 s after a result starts

# Words that say nothing about a moment (English), and so are never the words remembered.
STOP = set("""a an the and or but if then else so of to in on at by for with about against between into through during before after above below from up down out off over under again further once here there when where why how all any both each few more most other some such no nor not only own same than too very s t can will just don should now is are was were be been being have has had having do does did doing i me my myself we our ours ourselves you your yours yourself yourselves he him his himself she her hers herself it its itself they them their theirs themselves what which who whom this that these those am would could might must shall may d ll m o re ve y ain aren couldn didn doesn hadn hasn haven isn ma mightn mustn needn shan shouldn wasn weren won wouldn also get got go went going as
yeah yes okay ok oh um uh hm mhm mm huh unhunh uh-huh right well know like mean think really thing things something said say says gonna wanna kind sort lot one two three back see look come came want little good time people way make made take took put tell told got'em em cause""".split())

FORMS = [  # (key, what the person typed, group)
    ("detail-ask", "A question about the detail", "detail"),
    ("detail-key", "Words from around the detail", "detail"),
    ("two", "Two words you remember", "clip"),
    ("three", "Three words you remember", "clip"),
    ("ordinary", "Three ordinary words", "clip"),
    ("typo", "Two words, one mistyped", "clip"),
    ("described", "A description of the moment", "clip"),
]
PARTS = {"all": "", "tune": " for the part to tune on", "held-out": " for the held-out part"}


def words(text):
    """Lower-case words of a text, punctuation dropped."""
    return [w for w in re.sub(r"[^a-z0-9' ]+", " ", text.lower().replace("\u2019", "'")).split() if w.strip("'")]


def timed_words(clip):
    """(seconds, word) for every word of a clip's human transcript, spread evenly inside each timed line."""
    out = []
    for line in clip["segments"]:
        ws = words(line["text"])
        for i, w in enumerate(ws):
            out.append((line["start"] + (line["end"] - line["start"]) * i / len(ws), w))
    return out


def typo(text, seed):
    """One slip of the finger in the longer word: two letters swapped, one dropped or one wrong (never the first)."""
    r = random.Random(1000 + seed)
    ws = text.split()
    i = max(range(len(ws)), key=lambda k: len(ws[k]))
    w = ws[i]
    if len(w) < 4:
        return text
    j = r.randrange(1, len(w) - 1)
    op = r.choice(["swap", "drop", "wrong"])
    if op == "swap":
        w2 = w[:j] + w[j + 1] + w[j] + w[j + 2:]
    elif op == "drop":
        w2 = w[:j] + w[j + 1:]
    else:
        w2 = w[:j] + r.choice([c for c in "aeioustrnl" if c != w[j]]) + w[j + 1:]
    if w2 == w:
        w2 = w[:j] + w[j + 1:]
    ws[i] = w2
    return " ".join(ws)


def moments(reference, per_clip=2, seed=5):
    """Moments to search for, picked by rule from the human transcripts: 14 s of talk with at
    least 20 words, three of them distinctive (said in few clips). Two per clip, not overlapping.
    Each gets the searches a person might type: its two rarest words, its three rarest, three
    ordinary ones, and the two rarest with one typo."""
    names = sorted(reference)
    said = {n: timed_words(reference[n]) for n in names}
    df = collections.Counter(w for n in names for w in {w for _, w in said[n]})
    N = len(names)

    def idf(w):
        return math.log((N + 1) / (df.get(w, 0) + 0.5))

    rng = random.Random(seed)
    out = []
    for n in names:
        cands = []
        t = 0.0
        while t + MOMENT <= reference[n]["seconds"]:
            here = [w for at, w in said[n] if t <= at < t + MOMENT]
            good = []
            for w in here:
                if w in STOP or len(w) < 4 or not w.isalpha() or df[w] > max(2, 0.05 * N) or w in good:
                    continue
                good.append(w)
            if len(here) >= 20 and len(good) >= 3:
                cands.append((t, good))
            t += MOMENT / 2
        rng.shuffle(cands)
        picked = []
        for t, good in cands:
            if all(abs(t - p[0]) >= MOMENT for p in picked):
                picked.append((t, good))
            if len(picked) == per_clip:
                break
        for t, good in picked:
            ranked = sorted(good, key=lambda w: -idf(w))
            middle = idf(ranked[len(ranked) // 2])
            two = " ".join(ranked[:2])
            out.append({
                "clip": n, "start": t, "end": t + MOMENT,
                "two": two,
                "three": " ".join(ranked[:3]),
                "ordinary": " ".join(sorted(good, key=lambda w: abs(idf(w) - middle))[:3]),
                "typo": typo(two, len(out)),
            })
    return out


def questions(folder):
    """Every search of a set: the rule-made ones from reference.json, then questions.json."""
    out = []
    ref = os.path.join(folder, "reference.json")
    if os.path.exists(ref):
        for m in moments(json.load(open(ref, encoding="utf-8"))):
            for form in ("two", "three", "ordinary", "typo"):
                out.append({"form": form, "clip": m["clip"], "start": m["start"], "end": m["end"], "text": m[form]})
    hand = os.path.join(folder, "questions.json")
    if os.path.exists(hand):
        for q in json.load(open(hand, encoding="utf-8")):
            base = {"clip": q["clip"], "start": q["start"], "end": q["end"]}
            if q["kind"] == "described":
                out.append({**base, "form": "described", "text": q["ask"]})
            elif q["kind"] == "detail":
                for form in ("ask", "key"):
                    if q.get(form):
                        out.append({**base, "form": "detail-" + form, "text": q[form], "answer": q.get("answer", "")})
            else:
                raise SystemExit(f"questions.json: unknown kind {q['kind']!r}")
    return out


def recording(clip):
    """The recording a clip was cut from: its file name without the extension and a last -<number>."""
    return re.sub(r"-\d+$", "", os.path.splitext(clip)[0])


def held_out(clip):
    """Whether a clip is in the held-out part: two recordings in five, by a hash of the recording's
    name. Every clip of a recording is on one side, and the sides never change."""
    return int(hashlib.sha256(recording(clip).encode("utf-8")).hexdigest(), 16) % 5 < 2


# ---------- Lake, through its command line

def lake(library, *args):
    """Run `lake --library LIBRARY --json ARGS` and give back what it printed. A failure stops the run."""
    p = subprocess.run([LAKE, "--library", library, "--json", *args], capture_output=True, text=True, encoding="utf-8", errors="replace")
    if p.returncode != 0:
        raise SystemExit(f"lake {' '.join(args[:2])} failed:\n{p.stderr.strip()[-800:]}")
    return p.stdout


def parse(stdout):
    """The JSON value a `lake --json` command printed (log lines may come before it)."""
    lines = stdout.splitlines()
    for i, line in enumerate(lines):
        if line[:1] in "[{":
            try:
                return json.loads("\n".join(lines[i:]))
            except ValueError:
                continue
    raise ValueError("no JSON in the output")


def imported(library):
    """{clip file name: memory id} for the clips that are in the library and fully processed."""
    return {m["source_name"]: m["id"] for m in parse(lake(library, "list", "--limit", "1000000")) if m.get("status") == "done"}


def build(folder, models, jobs):
    """Make SET/library hold the set's clips, with this Lake's models and index: `lake models
    pull`, `lake reindex`, then `lake import` for the clips that are not there. Returns
    (library, {file: id})."""
    library = os.path.join(folder, "library")
    clips = os.path.join(folder, "clips")
    files = sorted(f for f in os.listdir(clips) if not f.startswith("."))
    os.makedirs(library, exist_ok=True)
    own = os.path.join(library, "models")
    if models and not os.path.exists(own):  # one download for every set
        os.makedirs(models, exist_ok=True)
        try:
            os.symlink(os.path.abspath(models), own, target_is_directory=True)
        except OSError:
            pass  # no links here (Windows without the right): this library gets its own copy
    uses = parse(lake(library, "config"))["models"]
    there = {line.split()[1] for line in lake(library, "models", "list").splitlines() if line.startswith("ok ")}
    for m in (uses.get(k) for k in ("vad", "transcriber", "router")):  # what a person's Lake has installed
        if m and m not in there:
            print(f"  downloading {m}", flush=True)
            lake(library, "models", "pull", m)
    print("  indexing (`lake reindex`)", flush=True)  # this Lake's own index, also over what another build imported
    lake(library, "reindex")
    have = imported(library)
    todo = [f for f in files if f not in have]
    if todo:
        print(f"  importing {len(todo)} of {len(files)} clips through `lake import`, {jobs} at a time (log: {folder}/import-*.log)", flush=True)
        t0 = time.time()
        procs = []
        for i in range(jobs):
            part = todo[i::jobs]
            if part:
                log = open(os.path.join(folder, f"import-{i}.log"), "w", encoding="utf-8")
                procs.append(subprocess.Popen([LAKE, "--library", library, "import", *[os.path.join(clips, f) for f in part]], stdout=subprocess.DEVNULL, stderr=log))
        said = time.time()
        while any(p.poll() is None for p in procs):
            time.sleep(2)
            if time.time() - said > 120:
                said = time.time()
                print(f"    {len(set(imported(library)) & set(files))} of {len(files)} after {(said - t0) / 60:.0f} min", flush=True)
        have = imported(library)
        missing = [f for f in files if f not in have]
        if missing:
            raise SystemExit(f"{len(missing)} clips did not import (first: {missing[0]}); see {folder}/import-*.log")
        print(f"  imported in {(time.time() - t0) / 60:.1f} min", flush=True)
    return library, {f: have[f] for f in files}


def span(m):
    """(start, end) in seconds of a result's moment, or None when it carries no time."""
    a, b = m.get("start_ms"), m.get("end_ms")
    if a is None or b is None or m.get("in_title") or b <= a:
        return None
    return (a / 1000.0, b / 1000.0)


def results(found):
    """What a search answered, as [memory id, the moment shown, other moments listed], best first.
    A Lake without moments gives None and []. A memory listed twice keeps its first place."""
    out, at = [], {}
    for h in found:
        shown, more = span(h), [s for s in map(span, h.get("more") or []) if s]
        if h["id"] in at:
            out[at[h["id"]]][2].extend(([shown] if shown else []) + more)
        else:
            at[h["id"]] = len(out)
            out.append([h["id"], shown, more])
    return out


def search(library, text):
    return results(parse(lake(library, "search", "--", text)))


# ---------- scoring

def overlaps(s, a, b):
    return s[0] < b and s[1] > a


def reaches(s, a, b):
    """Playing from where this moment starts gets to [a, b] within HEAR seconds (or the moment covers it)."""
    return overlaps(s, a, b) or (s[0] - LEAD < b and s[0] + HEAR > a)


def score(q, found, target):
    """How one search did. `found` is results(); `target` the memory id of the clip that holds the moment."""
    order = [r[0] for r in found]
    rank = order.index(target) if target in order else None
    a, b = q["start"], q["end"]
    out = {"rank": rank, "results": len(found), "timed": any(r[1] for r in found)}
    if q["form"].startswith("detail"):
        mine = [r for r in found[:3] if r[0] == target]
        out["found"] = any(r[1] is not None and reaches(r[1], a, b) for r in mine)
        out["quoted"] = any(r[1] is not None and overlaps(r[1], a, b) for r in mine)
        out["listed"] = out["found"] or any(reaches(s, a, b) for r in mine for s in r[2])
    else:
        out["moment"] = rank == 0 and found[0][1] is not None and overlaps(found[0][1], a, b)
    return out


def share(rows, test):
    return round(100.0 * sum(1 for r in rows if test(r)) / len(rows), 1) if rows else None


def summarise(scored):
    """Per form of search: the shares the tables print. Moment and detail shares are None for a Lake whose results carry no times."""
    timed = any(s["timed"] for _, s in scored)
    out = {}
    for form, _, group in FORMS:
        rows = [s for q, s in scored if q["form"] == form]
        if not rows:
            continue
        if group == "detail":
            out[form] = {
                "n": len(rows),
                "clip_in_3": share(rows, lambda r: r["rank"] is not None and r["rank"] < 3),
                "found_in_3": share(rows, lambda r: r["found"]) if timed else None,
                "quoted_in_3": share(rows, lambda r: r["quoted"]) if timed else None,
                "listed_in_3": share(rows, lambda r: r["listed"]) if timed else None,
            }
        else:
            out[form] = {
                "n": len(rows),
                "clip_first": share(rows, lambda r: r["rank"] == 0),
                "clip_in_5": share(rows, lambda r: r["rank"] is not None and r["rank"] < 5),
                "nothing": share(rows, lambda r: r["results"] == 0),
                "moment_first": share(rows, lambda r: r["moment"]) if timed else None,
            }
    return out


def pct(v):
    return "no times" if v is None else f"{v:.1f}%"


def table(summary):
    lines = []
    detail = [(k, label) for k, label, g in FORMS if g == "detail" and k in summary]
    if detail:
        lines.append(f"  {'Finding a detail (the answer is not in the search)':52s}{'n':>5s}{'clip in':>12s}{'detail in':>12s}{'in the':>12s}{'with other':>12s}")
        lines.append(f"  {'':52s}{'':>5s}{'first 3':>12s}{'first 3':>12s}{'quote':>12s}{'moments':>12s}")
        for k, label in detail:
            s = summary[k]
            lines.append(f"    {label:50s}{s['n']:5d}{pct(s['clip_in_3']):>12s}{pct(s['found_in_3']):>12s}{pct(s['quoted_in_3']):>12s}{pct(s['listed_in_3']):>12s}")
    clip = [(k, label) for k, label, g in FORMS if g == "clip" and k in summary]
    if clip:
        lines.append(f"  {'Finding the clip':52s}{'n':>5s}{'first':>12s}{'in first 5':>12s}{'nothing':>12s}{'moment':>12s}")
        for k, label in clip:
            s = summary[k]
            lines.append(f"    {label:50s}{s['n']:5d}{pct(s['clip_first']):>12s}{pct(s['clip_in_5']):>12s}{pct(s['nothing']):>12s}{pct(s['moment_first']):>12s}")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("sets", nargs="+", metavar="SET")
    ap.add_argument("--models", help="one models folder for every set's library (linked into each)")
    ap.add_argument("--jobs", type=int, default=2, help="`lake import` processes at a time (default 2)")
    ap.add_argument("--label", default="lake", help="names the results file: SET/results-<label>.json")
    ap.add_argument("--misses", type=int, default=0, metavar="N", help="print up to N failed searches per form")
    ap.add_argument("--part", choices=list(PARTS), default="all", help="run only the searches for clips of the part to tune on, or of the held-out part (every clip stays in the library)")
    a = ap.parse_args()
    if not os.path.exists(LAKE):
        raise SystemExit(f"no lake binary at {LAKE}: build it (cargo build --release -p lake-cli) or set LAKE_BIN")
    version = subprocess.run([LAKE, "--version"], capture_output=True, text=True).stdout.strip()
    for folder in a.sets:
        folder = os.path.abspath(folder)
        name = os.path.basename(folder)
        print(f"== {name}: {version} ({LAKE})", flush=True)
        library, ids = build(folder, a.models, a.jobs)
        qs = questions(folder)
        stray = sorted({q["clip"] for q in qs} - set(ids))
        if stray:
            raise SystemExit(f"{len(stray)} clips are asked about but not in clips/ (first: {stray[0]})")
        if a.part != "all":  # after the rule has made its searches, so each one is the same as in a whole run
            qs = [q for q in qs if held_out(q["clip"]) == (a.part == "held-out")]
        t0 = time.time()
        with concurrent.futures.ThreadPoolExecutor(min(8, os.cpu_count() or 1)) as pool:
            found = list(pool.map(lambda q: search(library, q["text"]), qs))
        scored = [(q, score(q, f, ids[q["clip"]])) for q, f in zip(qs, found)]
        summary = summarise(scored)
        print(f"  {len(ids)} clips, {len(qs)} searches{PARTS[a.part]} in {time.time() - t0:.0f} s")
        print(table(summary), flush=True)
        for form, label, group in FORMS if a.misses else []:
            timed = group == "detail" and summary.get(form, {}).get("found_in_3") is not None
            bad = [(q, s) for q, s in scored if q["form"] == form and not (s["found"] if timed else s["rank"] is not None and s["rank"] < (3 if group == "detail" else 5))]
            for q, s in bad[: a.misses]:
                where = "clip not listed" if s["rank"] is None else f"clip listed {s['rank'] + 1}."
                print(f"  MISS {label}: {q['text']!r} -> {q['clip']} at {q['start']:.0f} s, {where}" + (f" (answer: {q['answer']})" if q.get("answer") else ""))
        out = os.path.join(folder, f"results-{a.label}{'' if a.part == 'all' else '-' + a.part}.json")
        json.dump({"set": name, "lake": version, "clips": len(ids), "part": a.part, "summary": summary,
                   "searches": [{"form": q["form"], "clip": q["clip"], "held_out": held_out(q["clip"]), "start": q["start"], "text": q["text"], **s} for q, s in scored]},
                  open(out, "w", encoding="utf-8"), indent=1)
        print(f"  {out}")


if __name__ == "__main__":
    main()
