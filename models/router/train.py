#!/usr/bin/env python3
"""Train and evaluate Lake's memory router (models/router/heads.json).

The router turns a transcript into labels (conversation, reminder, idea, research,
list, media), more than one at a time. It embeds short spans of the transcript with a
small sentence-embedding model and scores each span with one logistic head per label.
This script trains those heads and measures them; the Rust side (crates/lake-ml/src/
router.rs) runs the same spans, the same embedder and the same heads.

    python3 models/router/train.py --embedder <dir> [--massive <dir>] [--out heads.json]

<dir> holds model.onnx + tokenizer.json of the embedder (see models/manifest.toml).
--massive points at an unpacked MASSIVE 1.1 (CC BY 4.0) for the extra training rows and
the multilingual check. Results go to stdout and, with --report, to a JSON file.

Thresholds are chosen on out-of-fold predictions over the TRAINING data only. The
held-out file data/eval-clips.txt is scored once, at the end, and never tuned on.
"""
from __future__ import annotations

import argparse
import json
import math
import random
import re
import statistics
import sys
import time
from pathlib import Path

import numpy as np
import warnings

warnings.filterwarnings("ignore", category=FutureWarning)

HERE = Path(__file__).resolve().parent
LABELS = ["conversation", "reminder", "idea", "research", "list", "media"]
# Labels a single sentence can carry (scored per span, a clip takes its best span).
SPAN_LABELS = ["reminder", "idea", "research", "list"]
# Labels that describe the whole passage (scored per chunk, a clip takes the mean).
PASSAGE_LABELS = ["conversation", "media"]

# ---------------------------------------------------------------- spans (mirrors router.rs)

SENT_END = re.compile(r"(?<=[.!?])\s+")
WORD = re.compile(r"\S+")
LONG_RUN = 32  # words: a "sentence" longer than this is unpunctuated speech
RUN_WIN, RUN_STEP = 20, 10
MIN_WORDS = 4  # shorter sentences join the next one ("Reminder. Call the dentist.")
CHUNK_WORDS = 64
MAX_TOKENS = 128


def sentences(text: str) -> list[str]:
    out = []
    for line in text.splitlines():
        for s in SENT_END.split(line.strip()):
            s = s.strip()
            if s:
                out.append(s)
    return out


def spans(text: str) -> list[str]:
    """Sentence-sized pieces: what a reminder or a list item fits in."""
    out: list[str] = []
    carry = ""
    for s in sentences(text):
        words = s.split()
        if len(words) > LONG_RUN:
            if carry:
                out.append(carry)
                carry = ""
            for i in range(0, max(1, len(words) - RUN_WIN + RUN_STEP), RUN_STEP):
                out.append(" ".join(words[i : i + RUN_WIN]))
            continue
        s = f"{carry} {s}".strip() if carry else s
        if len(s.split()) < MIN_WORDS:
            carry = s
            continue
        carry = ""
        out.append(s)
    if carry:
        if out and len(out[-1].split()) <= LONG_RUN:
            out[-1] = f"{out[-1]} {carry}"
        else:
            out.append(carry)
    return out


def chunks(text: str) -> list[str]:
    """Passage-sized pieces: enough turns to tell a conversation from a monologue."""
    out: list[str] = []
    cur: list[str] = []
    n = 0
    for s in sentences(text):
        w = len(s.split())
        if cur and n + w > CHUNK_WORDS:
            out.append(" ".join(cur))
            cur, n = [], 0
        if w > CHUNK_WORDS:
            words = s.split()
            for i in range(0, len(words), CHUNK_WORDS):
                out.append(" ".join(words[i : i + CHUNK_WORDS]))
            continue
        cur.append(s)
        n += w
    if cur:
        # a short tail joins the previous chunk rather than standing alone
        if out and n < CHUNK_WORDS // 4:
            out[-1] = f"{out[-1]} {' '.join(cur)}"
        else:
            out.append(" ".join(cur))
    return out


# ---------------------------------------------------------------- passage shape (mirrors router.rs)

# Words that open a reply. A conversation is full of them; a monologue, a news read or a
# film scene much less so. English, Hungarian and German, lower case.
REPLY = set("""yes yeah yep no nope okay ok sure right fine oh ah thanks thank great good cool
really wow hmm mm well exactly true deal perfect lovely igen nem jó oké persze tényleg köszi
köszönöm hát ja nein genau gut danke stimmt echt klar""".split())
YOU = set("you your you're you've you'll te téged neked veled ti du dich dir ihr sie".split())
SHAPE_DIMS = 7


def shape(text: str) -> list[float]:
    """Seven numbers about how a passage is spoken, not what it is about."""
    sents = sentences(text)
    words = [w.strip(".,!?;:\"'").lower() for w in text.split()]
    words = [w for w in words if w]
    n = max(len(words), 1)
    ns = max(len(sents), 1)
    q = sum(1 for s in sents if s.endswith("?")) / ns
    short = sum(1 for s in sents if len(s.split()) <= 3) / ns
    reply = sum(1 for s in sents if s.split()[0].strip(".,!?").lower() in REPLY) / ns
    you = sum(1 for w in words if w in YOU) / n
    density = min(ns / n * 10.0, 3.0)  # sentences per ten words
    mean_len = min(n / ns / 20.0, 3.0)
    size = min(math.log1p(n) / math.log1p(64), 1.5)  # a two-word sigh is no conversation
    return [q, short, reply, you * 10.0, density, mean_len, size]


# ---------------------------------------------------------------- embedder


class Embedder:
    def __init__(self, path: Path, prefix: str = "", pooling: str = "mean"):
        import onnxruntime as ort
        from tokenizers import Tokenizer

        self.tok = Tokenizer.from_file(str(path / "tokenizer.json"))
        self.tok.enable_truncation(MAX_TOKENS)
        self.tok.no_padding()
        opts = ort.SessionOptions()
        opts.intra_op_num_threads = 4
        self.sess = ort.InferenceSession(str(path / "model.onnx"), opts)
        self.inputs = {i.name for i in self.sess.get_inputs()}
        self.prefix = prefix
        self.pooling = pooling
        self.cache: dict[str, np.ndarray] = {}

    def embed(self, texts: list[str], batch: int = 32) -> np.ndarray:
        todo = [t for t in dict.fromkeys(texts) if t not in self.cache]
        # sort by length so a batch pads little
        todo.sort(key=len)
        for i in range(0, len(todo), batch):
            part = todo[i : i + batch]
            enc = self.tok.encode_batch([self.prefix + t for t in part])
            L = max(len(e.ids) for e in enc)
            ids = np.zeros((len(part), L), np.int64)
            mask = np.zeros((len(part), L), np.int64)
            for j, e in enumerate(enc):
                ids[j, : len(e.ids)] = e.ids
                mask[j, : len(e.ids)] = 1
            feed = {"input_ids": ids, "attention_mask": mask}
            if "token_type_ids" in self.inputs:
                feed["token_type_ids"] = np.zeros_like(ids)
            h = self.sess.run(None, feed)[0]
            if self.pooling == "cls":
                v = h[:, 0]
            else:
                m = mask[..., None].astype(np.float32)
                v = (h * m).sum(1) / np.maximum(m.sum(1), 1e-9)
            v = v / np.linalg.norm(v, axis=1, keepdims=True).clip(1e-12)
            for t, row in zip(part, v):
                self.cache[t] = row.astype(np.float32)
        return np.stack([self.cache[t] for t in texts]) if texts else np.zeros((0, 1), np.float32)


# ---------------------------------------------------------------- data


def load_segments(path: Path) -> list[tuple[str, set[str]]]:
    rows = []
    for line in path.read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        labels, text = line.split("\t", 1)
        rows.append((text.strip(), set() if labels == "-" else set(labels.split(","))))
    return rows


def load_blocks(path: Path) -> list[dict]:
    """`## header` blocks. Training: "## labels". Eval: "## id | labels | lang | note"."""
    out, cur = [], None
    for line in path.read_text().splitlines():
        if line.startswith("## "):
            parts = [p.strip() for p in line[3:].split("|")]
            if len(parts) == 1:
                cur = {"id": f"d{len(out)}", "labels": parts[0], "lang": "en", "note": "", "text": []}
            else:
                cur = {"id": parts[0], "labels": parts[1], "lang": parts[2], "note": parts[3], "text": []}
            raw = [] if cur["labels"] == "-" else cur["labels"].split(",")
            # "idea?" = either answer is right: the label is not scored for this clip
            cur["labels"] = {l for l in raw if not l.endswith("?")}
            cur["maybe"] = {l[:-1] for l in raw if l.endswith("?")}
            out.append(cur)
        elif line.startswith("#") and cur is None:
            continue
        elif cur is not None and line.strip():
            cur["text"].append(line.strip())
    for b in out:
        b["text"] = " ".join(b["text"])
    return out


MASSIVE_MAP = {
    "lists_createoradd": {"list"},
    "qa_factoid": {"research"},
    "qa_definition": {"research"},
}
# Assistant commands nobody says to a necklace: negatives for the span heads.
MASSIVE_NEG = (
    "iot_", "play_", "audio_", "music_", "general_joke", "general_greet", "alarm_query",
    "alarm_remove", "takeaway_order", "transport_taxi", "datetime_query", "lists_query",
    "lists_remove", "calendar_query", "calendar_remove", "email_query", "social_query",
    "weather_query", "news_query", "recommendation_", "cooking_recipe", "qa_stock",
    "qa_currency", "qa_maths",
)


def massive_rows(root: Path, locale: str, partition: str) -> list[tuple[str, set[str], str]]:
    rows = []
    f = root / "data" / f"{locale}.jsonl"
    for line in f.open():
        r = json.loads(line)
        if r["partition"] != partition:
            continue
        it, utt = r["intent"], r["utt"]
        if it in MASSIVE_MAP:
            rows.append((utt, set(MASSIVE_MAP[it]), it))
        elif it == "calendar_set" and re.search(r"\bremind", r.get("annot_utt", utt) if locale != "en-US" else utt):
            rows.append((utt, {"reminder"}, it))
        elif it.startswith(MASSIVE_NEG) or it in MASSIVE_NEG:
            rows.append((utt, set(), it))
    return rows


def massive_parallel_ids(root: Path, partition: str) -> dict[str, tuple[set[str], str]]:
    """English labels by MASSIVE id, so other locales carry the same (reminder needs the
    English text to see "remind")."""
    out = {}
    for line in (root / "data" / "en-US.jsonl").open():
        r = json.loads(line)
        if r["partition"] != partition:
            continue
        it = r["intent"]
        if it in MASSIVE_MAP:
            out[r["id"]] = (set(MASSIVE_MAP[it]), it)
        elif it == "calendar_set" and re.search(r"\bremind", r["utt"]):
            out[r["id"]] = ({"reminder"}, it)
        elif it.startswith(MASSIVE_NEG) or it in MASSIVE_NEG:
            out[r["id"]] = (set(), it)
    return out


def asr_style(text: str) -> str:
    """How Parakeet output looks on a bad day: no case, no punctuation."""
    t = re.sub(r"[^\w\s']", " ", text.lower())
    return re.sub(r"\s+", " ", t).strip()


# ---------------------------------------------------------------- training examples


def variants(text: str) -> list[str]:
    """The text as written and as unpunctuated ASR output (a list: sets of strings
    iterate in a different order every run, and the training must be reproducible)."""
    return list(dict.fromkeys([text, asr_style(text)]))


def build_training(segments, dialogues, massive, external=()):
    """Rows of (text, {label: 0/1} for the labels the row speaks to)."""
    span_rows: list[tuple[str, dict[str, int]]] = []
    passage_rows: list[tuple[str, dict[str, int]]] = []
    # Real conversations (external.py): the conversation head only. Nobody labelled their
    # spans, and as media negatives they teach the media head that TV drama (which reads
    # like any conversation) is not media: recall on media fell from 0.79 to 0.58 that way.
    for text in external:
        for c in chunks(text):
            passage_rows.append((c, {"conversation": 1}))
    for text, labels in segments:
        for t in variants(text):
            span_rows.append((t, {l: int(l in labels) for l in SPAN_LABELS}))
            # a single remark is neither a conversation nor (unless marked) media
            passage_rows.append((t, {l: int(l in labels) for l in PASSAGE_LABELS}))
    for b in dialogues:
        for variant in variants(b["text"]):
            for c in chunks(variant):
                passage_rows.append((c, {l: int(l in b["labels"]) for l in PASSAGE_LABELS}))
            for s in spans(variant):
                # A block's span labels are known only where the block has none of them;
                # a block marked "reminder" has one reminder sentence among many.
                y = {l: 0 for l in SPAN_LABELS if l not in b["labels"]}
                if y:
                    span_rows.append((s, y))
    # Monologues: two to four remarks by one speaker in a row. Neither a conversation nor
    # media, whatever they are about. Without these the passage heads learn that any
    # several sentences are a conversation.
    rng = random.Random(3)
    solo = [(t, l) for t, l in segments if not (l & set(PASSAGE_LABELS))]
    for _ in range(len(solo)):
        k = rng.randint(2, 4)
        picked = rng.sample(solo, k)
        text = " ".join(t for t, _ in picked)
        passage_rows.append((text, {"conversation": 0, "media": 0}))
    for text, labels, _ in massive:
        span_rows.append((text, {l: int(l in labels) for l in SPAN_LABELS}))
    return span_rows, passage_rows


HIDDEN = 0  # 0 = logistic heads; >0 = one hidden layer of this many ReLU units


class Head:
    """A label's scorer: logistic regression, or a one-hidden-layer MLP."""

    def __init__(self, X, y, C):
        self.mu = X.mean(0)
        self.sd = X.std(0) + 1e-6
        if HIDDEN:
            from sklearn.neural_network import MLPClassifier

            Z = (X - self.mu) / self.sd
            m = MLPClassifier((HIDDEN,), alpha=1.0 / C, max_iter=600, random_state=0, early_stopping=False)
            # balance classes by repeating the rarer one
            pos, neg = np.where(y == 1)[0], np.where(y == 0)[0]
            if len(pos) and len(neg):
                rep = np.concatenate([np.resize(pos, max(len(pos), len(neg))), np.resize(neg, max(len(pos), len(neg)))])
            else:
                rep = np.arange(len(y))
            m.fit(Z[rep], y[rep])
            self.mlp = m
        else:
            self.w, self.b = fit_logreg(X, y, C)

    def __call__(self, X):
        if HIDDEN:
            return self.mlp.predict_proba((X - self.mu) / self.sd)[:, 1]
        return sigmoid(X @ self.w + self.b)


def fit_logreg(X, y, C):
    from sklearn.linear_model import LogisticRegression

    m = LogisticRegression(C=C, max_iter=2000, class_weight="balanced")
    m.fit(X, y)
    return m.coef_[0].astype(np.float32), float(m.intercept_[0])


def sigmoid(z):
    return 1.0 / (1.0 + np.exp(-z))


def passage_vectors(emb: Embedder, texts: list[str]) -> np.ndarray:
    """A passage is the mean of its spans' vectors (renormalised), so a clip is embedded
    once, span by span, and the passage heads reuse those vectors."""
    out = []
    for t in texts:
        sp = spans(t) or [t]
        v = emb.embed(sp).mean(0)
        out.append(v / max(np.linalg.norm(v), 1e-12))
    return np.stack(out)


PASSAGE_FROM_SPANS = True


def featurize(emb: Embedder, texts: list[str], passage: bool) -> np.ndarray:
    X = passage_vectors(emb, texts) if passage and PASSAGE_FROM_SPANS else emb.embed(texts)
    if passage and USE_SHAPE:
        X = np.hstack([X, np.array([shape(t) for t in texts], np.float32)])
    return X


USE_SHAPE = True


def train_heads(emb: Embedder, span_rows, passage_rows, C: float, folds: int = 5, seed: int = 7, borrowed=frozenset()):
    """`borrowed` texts (external.py) are trained on but left out of the out-of-fold scores
    that pick thresholds, so the thresholds stay set by Lake's own kind of clip."""
    heads = {}
    oof = {}
    for label in LABELS:
        rows = span_rows if label in SPAN_LABELS else passage_rows
        rows = [(t, y[label]) for t, y in rows if label in y]
        X = featurize(emb, [t for t, _ in rows], label in PASSAGE_LABELS)
        y = np.array([v for _, v in rows])
        idx = list(range(len(rows)))
        random.Random(seed).shuffle(idx)
        pred = np.zeros(len(rows), np.float32)
        for k in range(folds):
            test = idx[k::folds]
            train = [i for j, i in enumerate(idx) if j % folds != k]
            pred[test] = Head(X[train], y[train], C)(X[test])
        heads[label] = Head(X, y, C)
        own = np.array([t not in borrowed for t, _ in rows])
        oof[label] = (pred[own], y[own])
    return heads, oof


def best_threshold(pred, y):
    best = (0.5, -1.0)
    for t in np.arange(0.2, 0.95, 0.01):
        p = pred >= t
        tp = float((p & (y == 1)).sum())
        fp = float((p & (y == 0)).sum())
        fn = float((~p & (y == 1)).sum())
        f1 = 2 * tp / max(2 * tp + fp + fn, 1)
        if f1 > best[1] + 1e-9:
            best = (float(t), f1)
    return best


# ---------------------------------------------------------------- scoring a clip


def score_clip(emb: Embedder, heads, text: str):
    sp = spans(text) or [text]
    ch = chunks(text) or [text]
    Es = emb.embed(sp)
    Ec = featurize(emb, ch, True)
    out = {}
    evidence = {}
    for label in SPAN_LABELS:
        p = heads[label](Es)
        i = int(p.argmax())
        out[label] = float(p[i])
        evidence[label] = sp[i]
    weights = np.array([len(c.split()) for c in ch], np.float32)
    for label in PASSAGE_LABELS:
        p = heads[label](Ec)
        out[label] = float((p * weights).sum() / weights.sum())
    return out, evidence


def prf(tp, fp, fn):
    p = tp / max(tp + fp, 1)
    r = tp / max(tp + fn, 1)
    f = 2 * p * r / max(p + r, 1e-9)
    return p, r, f


def evaluate(emb, heads, thresholds, clips, title, show_errors=False):
    stats = {l: [0, 0, 0] for l in LABELS}
    exact = 0
    errors = []
    times = []
    for c in clips:
        t0 = time.perf_counter()
        emb.cache.clear() if hasattr(emb, "cache") else None
        scores, ev = score_clip(emb, heads, c["text"])
        times.append(time.perf_counter() - t0)
        only = c.get("only")
        maybe = c.get("maybe", set()) | ({l for l in LABELS if l not in only} if only else set())
        got = {l for l in LABELS if scores[l] >= thresholds[l]} - maybe
        want = c["labels"]
        for l in LABELS:
            if l in got and l in want:
                stats[l][0] += 1
            elif l in got:
                stats[l][1] += 1
            elif l in want:
                stats[l][2] += 1
        if got == want:
            exact += 1
        else:
            errors.append((c["id"], sorted(want), sorted(got), {k: round(v, 2) for k, v in scores.items()}, c["note"]))
    res = {"title": title, "n": len(clips), "exact": exact / max(len(clips), 1), "labels": {}}
    tps = fps = fns = 0
    for l, (tp, fp, fn) in stats.items():
        p, r, f = prf(tp, fp, fn)
        res["labels"][l] = {"precision": p, "recall": r, "f1": f, "support": tp + fn}
        tps, fps, fns = tps + tp, fps + fp, fns + fn
    res["micro_f1"] = prf(tps, fps, fns)[2]
    res["macro_f1"] = statistics.mean(v["f1"] for v in res["labels"].values() if v["support"] > 0)
    res["ms_median"] = 1000 * statistics.median(times)
    res["ms_p95"] = 1000 * sorted(times)[int(0.95 * (len(times) - 1))]
    print(f"\n== {title}: {len(clips)} clips, exact {res['exact']:.1%}, micro F1 {res['micro_f1']:.3f}, macro F1 {res['macro_f1']:.3f}, "
          f"{res['ms_median']:.1f} ms median, {res['ms_p95']:.1f} ms p95")
    for l, v in res["labels"].items():
        if v["support"] or stats[l][1]:
            print(f"   {l:13s} P {v['precision']:.2f}  R {v['recall']:.2f}  F1 {v['f1']:.2f}  (n={v['support']}, fp={stats[l][1]})")
    if show_errors:
        for e in errors:
            print("   x", e)
    res["errors"] = errors
    return res


def evaluate_spans(heads, thresholds, emb, rows, title):
    """Single utterances (MASSIVE): only the span labels apply."""
    stats = {l: [0, 0, 0] for l in SPAN_LABELS}
    X = emb.embed([t for t, _, _ in rows])
    for label in SPAN_LABELS:
        p = heads[label](X) >= thresholds[label]
        y = np.array([label in labels for _, labels, _ in rows])
        stats[label] = [int((p & y).sum()), int((p & ~y).sum()), int((~p & y).sum())]
    print(f"\n== {title}: {len(rows)} utterances")
    out = {}
    for l, (tp, fp, fn) in stats.items():
        p, r, f = prf(tp, fp, fn)
        out[l] = {"precision": p, "recall": r, "f1": f, "support": tp + fn}
        print(f"   {l:13s} P {p:.2f}  R {r:.2f}  F1 {f:.2f}  (n={tp + fn}, fp={fp})")
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--embedder", required=True, type=Path)
    ap.add_argument("--embedder-id", default="multilingual-e5-base")
    ap.add_argument("--prefix", default="")
    ap.add_argument("--pooling", default="mean")
    ap.add_argument("--massive", type=Path)
    ap.add_argument("--C", type=float, default=4.0)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--report", type=Path)
    ap.add_argument("--errors", action="store_true")
    ap.add_argument("--locales", default="de-DE,hu-HU")
    ap.add_argument("--no-shape", action="store_true")
    ap.add_argument("--dev-only", action="store_true")
    ap.add_argument("--fixtures", action="store_true", help="write fixtures/ for the Rust tests")
    ap.add_argument("--hidden", type=int, default=0)
    ap.add_argument("--chunk-vectors", action="store_true", help="embed passages whole (slower)")
    ap.add_argument("--external", type=Path, help="corpora fetched by external.py: evaluate on them")
    ap.add_argument("--external-train", type=int, default=0, help="and train on up to N windows of each corpus's training half")
    a = ap.parse_args()
    global USE_SHAPE, HIDDEN, PASSAGE_FROM_SPANS
    PASSAGE_FROM_SPANS = not a.chunk_vectors
    HIDDEN = a.hidden
    USE_SHAPE = not a.no_shape

    emb = Embedder(a.embedder, a.prefix, a.pooling)
    segments = load_segments(HERE / "data" / "train-segments.tsv")
    dialogues = load_blocks(HERE / "data" / "train-dialogues.txt")
    massive_train = massive_rows(a.massive, "en-US", "train") if a.massive else []
    # Keep MASSIVE from drowning out the Droplet-style rows: at most 300 per intent group.
    rng = random.Random(1)
    by: dict[str, list] = {}
    for r in massive_train:
        key = r[2] if r[1] else "neg"
        by.setdefault(key, []).append(r)
    massive_train = [r for k, v in by.items() for r in rng.sample(v, min(len(v), 600 if k == "neg" else 300))]
    import external

    ext_train = external.training(a.external, a.external_train) if a.external and a.external_train else []
    span_rows, passage_rows = build_training(segments, dialogues, massive_train, ext_train)
    print(f"training rows: {len(span_rows)} span, {len(passage_rows)} passage ({len(massive_train)} from MASSIVE)")

    t0 = time.time()
    borrowed = frozenset(c for t in ext_train for c in chunks(t))
    heads, oof = train_heads(emb, span_rows, passage_rows, a.C, borrowed=borrowed)
    thresholds = {}
    print("\nout-of-fold (training data, used to pick thresholds):")
    for l in LABELS:
        t, f1 = best_threshold(*oof[l])
        thresholds[l] = round(t, 2)
        print(f"   {l:13s} threshold {t:.2f}  OOF F1 {f1:.3f}")
    print(f"trained in {time.time() - t0:.1f} s")

    clips = load_blocks(HERE / "data" / "eval-clips.txt")
    report = {"embedder": a.embedder_id, "C": a.C, "thresholds": thresholds}
    en = [c for c in clips if c["lang"] == "en"]
    other = [c for c in clips if c["lang"] != "en"]
    # Odd ids are the dev half (model choices were compared on it), even ids the test
    # half (looked at only to report). The whole set is reported too.
    dev = [c for c in en if int(c["id"][1:]) % 2 == 1]
    test = [c for c in en if int(c["id"][1:]) % 2 == 0]
    report["eval_dev"] = evaluate(emb, heads, thresholds, dev, "held-out clips, dev half (English)", a.errors)
    indep = load_blocks(HERE / "data" / "eval-independent.txt")
    report["eval_independent"] = evaluate(emb, heads, thresholds, indep, "independent clips (not written for the router)", a.errors)
    if a.external:
        for name, texts in external.evaluation(a.external).items():
            clips_x = [{"id": f"{name}{i}", "labels": {"conversation"}, "only": {"conversation", "media"}, "note": "", "text": t}
                       for i, t in enumerate(texts)]
            report[f"eval_{name}"] = evaluate(emb, heads, thresholds, clips_x, f"{name}: real conversations (conversation and media only)", False)
    if a.dev_only:
        print(json.dumps({"dev_micro": round(report["eval_dev"]["micro_f1"], 3), "dev_exact": round(report["eval_dev"]["exact"], 3)}))
        return
    report["eval_test"] = evaluate(emb, heads, thresholds, test, "held-out clips, test half (English)", a.errors)
    report["eval_en"] = evaluate(emb, heads, thresholds, en, "held-out clips (English)", False)
    if other:
        report["eval_other"] = evaluate(emb, heads, thresholds, other, "held-out clips (Hungarian, German)", a.errors)
    if a.massive:
        test = massive_rows(a.massive, "en-US", "test")
        report["massive_en"] = evaluate_spans(heads, thresholds, emb, test, "MASSIVE en-US test (assistant commands)")
        ids = massive_parallel_ids(a.massive, "test")
        for loc in [l for l in a.locales.split(",") if l]:
            rows = []
            for line in (a.massive / "data" / f"{loc}.jsonl").open():
                r = json.loads(line)
                if r["id"] in ids and r["partition"] == "test":
                    labels, it = ids[r["id"]]
                    rows.append((r["utt"], labels, it))
            report[f"massive_{loc}"] = evaluate_spans(heads, thresholds, emb, rows, f"MASSIVE {loc} test")

    if a.fixtures:
        # For the Rust tests (crates/lake-ml/src/router.rs): the span, chunk and
        # shape rules on every text we have, and the scores of the held-out clips.
        fx = HERE / "fixtures"
        fx.mkdir(exist_ok=True)
        texts = [t for t, _ in segments] + [b["text"] for b in dialogues] + [c["text"] for c in clips]
        texts += [asr_style(t) for t in texts[:200]]
        texts += ["", "   ", "Okay.", "Hi. Ok. Yes.", "one two three four five " * 20, "Line one.\nLine two!  Three?"]
        rows = [{"text": t, "spans": spans(t), "chunks": chunks(t), "shapes": [shape(c) for c in chunks(t)]} for t in texts]
        (fx / "text.json").write_text(json.dumps(rows, ensure_ascii=False) + "\n")
        sc = []
        for c in clips:
            s_, _ = score_clip(emb, heads, c["text"])
            sc.append({"id": c["id"], "text": c["text"], "scores": {k: round(v, 6) for k, v in s_.items()}})
        (fx / "scores.json").write_text(json.dumps(sc, ensure_ascii=False) + "\n")
        print(f"wrote {fx}/text.json ({len(rows)} texts) and scores.json ({len(sc)} clips)")
    if a.out:
        data = {
            "version": 1,
            "embedder": a.embedder_id,
            "prefix": a.prefix,
            "pooling": a.pooling,
            "dims": int(emb.embed(["x"]).shape[1]),
            "shape_dims": SHAPE_DIMS if USE_SHAPE else 0,
            "span": {"long_run": LONG_RUN, "run_win": RUN_WIN, "run_step": RUN_STEP, "min_words": MIN_WORDS,
                     "chunk_words": CHUNK_WORDS, "max_tokens": MAX_TOKENS},
            "labels": [
                {
                    "id": l,
                    "scope": "span" if l in SPAN_LABELS else "passage",
                    "threshold": thresholds[l],
                    "bias": round(heads[l].b, 6),
                    "weights": [round(float(x), 6) for x in heads[l].w],
                }
                for l in LABELS
            ],
        }
        a.out.write_text(json.dumps(data, separators=(",", ":")) + "\n")
        print(f"\nwrote {a.out}")
    if a.report:
        a.report.write_text(json.dumps(report, indent=1, default=list))


if __name__ == "__main__":
    main()
