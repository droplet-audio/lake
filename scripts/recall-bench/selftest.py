"""Checks the recall benchmark itself: the word rule, the rule-made searches, the
scoring, the held-out part, and a whole run against a stand-in for `lake` that
answers from an invented transcript, once as today's Lake answers and once with
moments.

  python3 scripts/recall-bench/selftest.py

Needs no audio, no models and no built Lake. bench.sh runs it before it measures.
"""
import contextlib, io, json, os, stat, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import recall

# Three invented clips. Each line of talk is 7 s long. By its name, the third is in the held-out part.
TALK = {
    "bicycle.flac": (28, [
        (0, "The mechanic said my bicycle needs a new derailleur and both brake cables replaced."),
        (7, "He quoted eighty-five euros including labour and promised it would be ready Thursday."),
        (14, "Meanwhile I borrowed my sister's scooter to commute across the river every morning."),
        (21, "The ferry leaves at seven fifteen and the crossing takes about twelve minutes."),
    ]),
    "garden.flac": (28, [
        (0, "We carried the lawnmower into the garden shed before the thunderstorm arrived on Saturday."),
        (7, "The plywood roof still leaks near the window so the workbench got soaked again."),
        (14, "Grandma wants forty tulip bulbs planted along the fence before the first frost."),
        (21, "The hardware store sells them for nine dollars a dozen until the end of October."),
    ]),
    "recipe.flac": (80, [
        (0, "Start by roasting the pumpkin with garlic and thyme until the edges turn golden."),
        (7, "Then simmer everything in vegetable stock for twenty minutes and blend it smooth."),
        (60, "My uncle always stirs in a spoonful of miso and a splash of vinegar."),
        (67, "It keeps in the freezer for three months if you leave out the cream."),
    ]),
}
REFERENCE = {f: {"seconds": s, "segments": [{"start": t, "end": t + 7, "text": x} for t, x in lines]} for f, (s, lines) in TALK.items()}
QUESTIONS = [
    {"kind": "described", "clip": "recipe.flac", "start": 0, "end": 14, "ask": "roasting pumpkin and garlic for the soup"},
    # the stand-in shows the line before the answer: found (it is said within 30 s), not quoted
    {"kind": "detail", "clip": "bicycle.flac", "start": 7, "end": 14, "ask": "what did the bicycle mechanic want for the derailleur", "key": "quoted labour ready", "answer": "eighty five euros"},
    # the stand-in shows the start of the clip, a minute before the answer, and lists the answer's line second
    {"kind": "detail", "clip": "recipe.flac", "start": 67, "end": 74, "ask": "roasting pumpkin garlic thyme and how long the freezer keeps it", "answer": "three months"},
]

# A stand-in for the lake binary: the commands recall.py uses, answered from reference.json.
STAND_IN = r'''#!/usr/bin/env python3
import json, os, re, sys
a = sys.argv[1:]
if a == ["--version"]:
    print("lake 0.0.0 (stand-in)"); sys.exit(0)
lib = a[a.index("--library") + 1]
a = [x for i, x in enumerate(a) if x != "--json" and x != "--library" and a[i - 1] != "--library"]
state = os.path.join(lib, "have")  # one empty file per imported clip: imports run side by side
have = {f: "M-" + f for f in sorted(os.listdir(state))} if os.path.isdir(state) else {}
words = lambda t: re.sub(r"[^a-z0-9' ]+", " ", t.lower()).split()
kind = "lake with moments" if os.environ.get("STAND_IN_MOMENTS") else "lake of today"
index = os.path.join(lib, "index-of")
if a == ["config"]:
    print(json.dumps({"models": {"transcriber": "heard", "vad": "quiet", "router": "sorted"}}))
elif a == ["models", "list"]:
    for m in ("heard", "quiet", "sorted"):
        print(("ok " if os.path.isdir(os.path.join(lib, "models", m)) else "-- ") + m + "   1 MB  a model")
elif a[:2] == ["models", "pull"]:
    os.makedirs(os.path.join(lib, "models", a[2]))
elif a == ["reindex"]:
    open(index, "w").write(kind)
    print(len(have), "memories indexed")
elif a[0] == "import":
    os.makedirs(state, exist_ok=True)
    for f in a[1:]:
        open(os.path.join(state, os.path.basename(f)), "w").close()
elif a[0] == "list":
    print(json.dumps([{"id": i, "source_name": f, "status": "done"} for f, i in have.items()]))
elif a[0] == "search":
    if not os.path.exists(index) or open(index).read() != kind:
        sys.exit("stand-in: this library's index was not made by this lake")
    ref = json.load(open(os.path.join(lib, "..", "reference.json")))
    q = set(words(a[a.index("--") + 1]))
    out = []
    for f, i in sorted(have.items()):
        lines = [(len(q & set(words(g["text"]))), g) for g in ref[f]["segments"]]
        if os.environ.get("STAND_IN_MOMENTS"):
            best = sorted([l for l in lines if l[0]], key=lambda l: -l[0])
            if best:
                m = lambda g: {"start_ms": int(g["start"] * 1000), "end_ms": int(g["end"] * 1000), "snippet": g["text"]}
                out.append((best[0][0], {"id": i, "rank": -best[0][0], **m(best[0][1]), "more": [m(g) for _, g in best[1:4]]}))
        elif q <= {w for _, g in lines for w in words(g["text"])}:  # today: every word, as written
            out.append((1, {"id": i, "snippet": "", "rank": -1.0}))
    print("\x1b[33m WARN\x1b[0m a line of log before the answer")
    print(json.dumps([h for _, h in sorted(out, key=lambda o: -o[0])], indent=2))
else:
    sys.exit("stand-in: unknown command " + " ".join(a))
'''


def units():
    assert recall.words("Don\u2019t STOP \u2014 it's 9:30, O'Brien!") == ["don't", "stop", "it's", "9", "30", "o'brien"]
    assert recall.typo("kitchen window", 3) == recall.typo("kitchen window", 3) != "kitchen window"
    assert recall.typo("kitchen window", 3).split()[1] == "window" and recall.typo("kitchen window", 3)[0] == "k"
    assert recall.typo("an ox", 1) == "an ox"  # nothing long enough to mistype
    assert recall.parse('\x1b[33m WARN\x1b[0m [not json]\n[log] line\n[\n {"id": "a"}\n]\n') == [{"id": "a"}]
    assert recall.parse("[]") == []

    # what Lake 0.2.1 prints, and what a Lake with moments prints
    today = recall.results([{"id": "a", "snippet": "x", "rank": -2.0}, {"id": "b", "snippet": "y", "rank": -1.0}])
    assert today == [["a", None, []], ["b", None, []]]
    timed = recall.results([
        {"id": "a", "start_ms": 40000, "end_ms": 52000, "more": [{"start_ms": 90000, "end_ms": 99000}, {"start_ms": 0, "end_ms": 0, "in_title": True}]},
        {"id": "b", "start_ms": 0, "end_ms": 0, "in_title": True},
        {"id": "a", "start_ms": 5000, "end_ms": 9000},  # a memory listed twice keeps its first place
    ])
    assert timed == [["a", (40.0, 52.0), [(90.0, 99.0), (5.0, 9.0)]], ["b", None, []]]

    detail = {"form": "detail-ask", "start": 60.0, "end": 64.0}
    s = recall.score(detail, timed, "a")
    assert (s["rank"], s["found"], s["quoted"], s["listed"]) == (0, True, False, True)  # said 8 s after the moment ends
    s = recall.score({**detail, "start": 44.0, "end": 47.0}, timed, "a")
    assert (s["found"], s["quoted"]) == (True, True)
    s = recall.score({**detail, "start": 95.0, "end": 97.0}, timed, "a")
    assert (s["found"], s["quoted"], s["listed"]) == (False, False, True)  # only another moment of the clip reaches it
    s = recall.score({**detail, "start": 30.0, "end": 36.5}, timed, "a")
    assert not s["found"] and recall.score({**detail, "start": 30.0, "end": 37.5}, timed, "a")["found"]  # 3 s of slack before the start
    s = recall.score(detail, timed, "c")
    assert (s["rank"], s["found"], s["listed"]) == (None, False, False)
    s = recall.score(detail, [["x", None, []]] * 3 + [["a", (60.0, 64.0), []]], "a")
    assert (s["rank"], s["found"]) == (3, False)  # right moment, but fourth
    assert recall.score(detail, today, "a") == {"rank": 0, "results": 2, "timed": False, "found": False, "quoted": False, "listed": False}

    clip = {"form": "two", "start": 40.0, "end": 54.0}
    assert recall.score(clip, timed, "a")["moment"] and not recall.score(clip, timed, "b")["moment"]
    assert not recall.score({**clip, "start": 52.0, "end": 66.0}, timed, "a")["moment"]  # touching is not overlapping
    assert recall.score(clip, [], "a") == {"rank": None, "results": 0, "timed": False, "moment": False}


def split():
    assert [recall.recording(f) for f in ("SBC001-3.flac", "Y-4lKE4djXg-0.flac", "MTG_30830-1.flac", "tuesday.wav")] == ["SBC001", "Y-4lKE4djXg", "MTG_30830", "tuesday"]
    assert [recall.held_out(f) for f in ("SBC001-0.flac", "SBC001-3.flac", "SBC002-1.flac", "Y-4lKE4djXg-2.flac")] == [False, False, True, True]
    assert [recall.held_out(f) for f in TALK] == [False, False, True]
    # The questions of this repository. If a count changes, the parts changed, and a search that
    # was tuned on one part has since seen the other.
    for name, details, described in (("conversations", (27, 68), (50, 120)), ("videos", (25, 44), (42, 96)), ("meetings", (158, 415), (184, 472))):
        for file, counts in (("details.json", details), ("described.json", described)):
            rows = json.load(open(os.path.join(HERE, "sets", name, file), encoding="utf-8"))
            assert (sum(recall.held_out(r["rec"] + "-0.flac") for r in rows), len(rows)) == counts, f"{name}/{file}: the held-out part changed"


def rule_made():
    ms = recall.moments(REFERENCE)
    assert ms == recall.moments(REFERENCE), "the rule is not repeatable"
    said = {f: recall.timed_words(c) for f, c in REFERENCE.items()}
    for m in ms:
        here = {w for t, w in said[m["clip"]] if m["start"] <= t < m["end"]}
        assert set(m["three"].split()) <= here and set(m["ordinary"].split()) <= here and m["two"] == " ".join(m["three"].split()[:2])
        assert m["typo"] != m["two"] and len(m["typo"].split()) == 2
        assert not any(o is not m and o["clip"] == m["clip"] and o["start"] < m["end"] and o["end"] > m["start"] for o in ms)
    # The rule draws with Python's seeded `random`. If this list changes, the searches changed, and
    # numbers measured before and after cannot be compared.
    assert [(m["clip"], m["start"], m["two"], m["typo"]) for m in ms] == PINNED, "the rule-made searches changed"


PINNED = [
    ("bicycle.flac", 0.0, "mechanic bicycle", "mechinic bicycle"),
    ("bicycle.flac", 14.0, "meanwhile borrowed", "meanwhiel borrowed"),
    ("garden.flac", 0.0, "carried lawnmower", "carried lawnmrwer"),
    ("garden.flac", 14.0, "grandma wants", "gransma wants"),
    ("recipe.flac", 56.0, "uncle always", "uncle alwasy"),
    ("recipe.flac", 0.0, "start roasting", "start roasing"),
]


def whole_run():
    if os.name == "nt":
        return print("whole run: skipped on Windows (the stand-in is a script)")
    with tempfile.TemporaryDirectory() as tmp:
        folder = os.path.join(tmp, "invented")
        os.makedirs(os.path.join(folder, "clips"))
        for f in TALK:
            open(os.path.join(folder, "clips", f), "w").close()
        json.dump(REFERENCE, open(os.path.join(folder, "reference.json"), "w"))
        json.dump(QUESTIONS, open(os.path.join(folder, "questions.json"), "w"))
        recall.LAKE = os.path.join(tmp, "lake")
        open(recall.LAKE, "w").write(STAND_IN)
        os.chmod(recall.LAKE, os.stat(recall.LAKE).st_mode | stat.S_IEXEC)
        n = len(recall.moments(REFERENCE))
        for moments, label in (("", "today"), ("1", "moments")):
            os.environ["STAND_IN_MOMENTS"] = moments
            sys.argv = ["recall.py", "--label", label, "--misses", "5", "--models", os.path.join(tmp, "models"), folder]
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                recall.main()
            got = json.load(open(os.path.join(folder, f"results-{label}.json")))["summary"]
            assert got == expected(n, bool(moments)), f"{label}: {json.dumps(got)}\n{printed.getvalue()}"
            assert ("no times" in printed.getvalue()) == (not moments)
        assert sorted(os.listdir(os.path.join(tmp, "models"))) == ["heard", "quiet", "sorted"]  # the config's models, in the shared folder

        # The two parts are the whole run cut in two by clip: the same searches with the same outcomes.
        whole = json.load(open(os.path.join(folder, "results-moments.json")))
        assert whole["part"] == "all" and {r["clip"] for r in whole["searches"] if r["held_out"]} == {"recipe.flac"}
        for part, held in (("tune", False), ("held-out", True)):
            sys.argv = ["recall.py", "--label", "moments", "--part", part, "--models", os.path.join(tmp, "models"), folder]
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                recall.main()
            got = json.load(open(os.path.join(folder, f"results-moments-{part}.json")))
            assert got["part"] == part and got["searches"] == [r for r in whole["searches"] if r["held_out"] == held], f"{part}:\n{printed.getvalue()}"
            assert f"{len(got['searches'])} searches for the " in printed.getvalue()


def expected(n, moments):
    """What the stand-in must score on the invented set. Today's kind of search wants every word
    as written, so it finds the words of the transcript and nothing mistyped or described."""
    words = {"n": n, "clip_first": 100.0, "clip_in_5": 100.0, "nothing": 0.0, "moment_first": 100.0 if moments else None}
    lost = {"n": n, "clip_first": 0.0, "clip_in_5": 0.0, "nothing": 100.0, "moment_first": None}
    one = {"n": 1, "clip_first": 0.0, "clip_in_5": 0.0, "nothing": 100.0, "moment_first": None}
    if not moments:
        return {"detail-ask": {"n": 2, "clip_in_3": 0.0, "found_in_3": None, "quoted_in_3": None, "listed_in_3": None},
                "detail-key": {"n": 1, "clip_in_3": 100.0, "found_in_3": None, "quoted_in_3": None, "listed_in_3": None},
                "two": words, "three": words, "ordinary": words, "typo": lost, "described": one}
    return {"detail-ask": {"n": 2, "clip_in_3": 100.0, "found_in_3": 50.0, "quoted_in_3": 0.0, "listed_in_3": 100.0},
            "detail-key": {"n": 1, "clip_in_3": 100.0, "found_in_3": 100.0, "quoted_in_3": 100.0, "listed_in_3": 100.0},
            "two": words, "three": words, "ordinary": words, "typo": words,
            "described": {"n": 1, "clip_first": 100.0, "clip_in_5": 100.0, "nothing": 0.0, "moment_first": 100.0}}


if __name__ == "__main__":
    units()
    split()
    rule_made()
    whole_run()
    print("recall-bench self-test: ok")
