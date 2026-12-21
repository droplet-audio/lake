#!/usr/bin/env python3
"""Train and evaluate Lake's memory router (models/router/heads.json).

The router gives every memory at least one of four labels: conversation, reminder and
research where they fit (more than one at a time), and memory for everything else. It
embeds short spans of the transcript with a small sentence-embedding model and scores them
with one logistic head each for conversation, reminder and research, and one for media
(TV, radio: never shown as a label, its parts are set aside before the others are read).
This script trains those heads and measures them; the Rust side (crates/lake-ml/src/
router.rs) runs the same spans, the same embedder and the same heads.

    python3 models/router/train.py --embedder <dir> [--massive <dir>] [--out heads.json]

<dir> holds model.onnx + tokenizer.json of the embedder (see models/manifest.toml).
--massive points at an unpacked MASSIVE 1.1 (CC BY 4.0) for the extra training rows and
the multilingual check. Results go to stdout and, with --report, to a JSON file.

--features bow trains the same heads on a bag of words (TF-IDF over words and word pairs)
instead of the embedder: the baseline the embedder has to beat. --dataset FILE scores a
file written by `lake dataset` (your own clips and the labels you set).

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
# What a memory can be called. "memory" has no head: it is what a clip is when it is none
# of the others (a thought, a note, a mic test, a film in the room).
LABELS = ["memory", "conversation", "reminder", "research"]
SPECIFIC = ["conversation", "reminder", "research"]
# What is trained. "media" is not a label: its passages are set aside and shown dimmed.
# "list" is not a label either: something to add to a list is a reminder, and a sentence is
# a reminder when the reminder head or the list head says so (see `span_scores`).
HEADS = ["conversation", "reminder", "research", "media", "list"]
# Labels a single sentence can set off (a clip takes its best span), and their heads.
SPAN_LABELS = ["reminder", "research"]
SPAN_HEADS = ["reminder", "research", "list"]
# Heads that describe the whole passage (scored per chunk, a clip takes the mean).
PASSAGE_LABELS = ["conversation", "media"]
# The data files were written for six labels. "idea" is now a plain memory. Something to
# add to a list ("we're out of milk, put it on the shopping list") is a reminder.


def today(labels) -> set[str]:
    """A row's labels as they are read today (the files still say idea, list, media)."""
    out = set(labels)
    if "list" in out:
        out.add("reminder")
    return out


def span_targets(labels) -> dict[str, int]:
    """What a row with these labels teaches each span head. The reminder head keeps to
    reminders as such ("remind me", "I have to"): a row that is only a list item teaches
    the list head and is left out of the reminder head's training, so that neither head
    has to learn two different things."""
    y = {l: int(l in labels) for l in SPAN_HEADS}
    if "list" in labels and "reminder" not in labels:
        del y["reminder"]
    return y


def onto(p, t_from: float, t_to: float):
    """Scores of one head on the scale of another: `t_from` lands on `t_to`, 0 on 0, 1 on 1."""
    p = np.asarray(p, np.float32)
    low = p * (t_to / t_from)
    high = t_to + (p - t_from) * ((1.0 - t_to) / (1.0 - t_from))
    return np.where(p < t_from, low, high)


def span_scores(heads, thresholds, E) -> dict[str, np.ndarray]:
    """Each span label's score for every span. Reminder is the higher of the reminder head
    and the list head, the list head's score first put on the reminder head's scale, so
    that one threshold (the reminder head's) decides."""
    rem = heads["reminder"](E)
    lst = onto(heads["list"](E), thresholds["list"], thresholds["reminder"])
    return {"reminder": np.maximum(rem, lst), "research": heads["research"](E)}


# ---------------------------------------------------------------- spans (mirrors router.rs)

SENT_END = re.compile(r"(?<=[.!?])\s+")
WORD = re.compile(r"\S+")
LONG_RUN = 32  # words: a "sentence" longer than this is unpunctuated speech
RUN_WIN, RUN_STEP = 20, 10
MIN_WORDS = 4  # shorter sentences join the next one ("Reminder. Call the dentist.")
CHUNK_WORDS = 64
MAX_TOKENS = 128


# A full stop after one of these does not end a sentence ("Dr. Halloran", "z.B. morgen").
# Lower case, without the final stop. router.rs holds the same list.
ABBREVIATIONS = set("mr mrs ms dr prof st mt jr sr vs lt col gen sgt capt e.g i.e bzw z.b ca nr pl kb".split())


def line_sentences(line: str) -> list[str]:
    out = []
    held = ""
    for s in SENT_END.split(line.strip()):
        s = s.strip()
        if not s:
            continue
        s = f"{held} {s}" if held else s
        last = s.split()[-1]
        if last.endswith(".") and last[:-1].lower() in ABBREVIATIONS:
            held = s
            continue
        held = ""
        out.append(s)
    if held:
        out.append(held)
    return out


def sentences(text: str) -> list[str]:
    return [s for line in text.splitlines() for s in line_sentences(line)]


def spans_at(text: str) -> list[tuple[str, int]]:
    """Sentence-sized pieces: what a reminder or a list item fits in. With each, the index
    of its first word among the clip's words (the words of its sentences, in order)."""
    out: list[tuple[str, int]] = []
    carry, carry_at = "", 0
    at = 0
    for s in sentences(text):
        words = s.split()
        here, at = at, at + len(words)
        if len(words) > LONG_RUN:
            if carry:
                out.append((carry, carry_at))
                carry = ""
            for i in range(0, max(1, len(words) - RUN_WIN + RUN_STEP), RUN_STEP):
                out.append((" ".join(words[i : i + RUN_WIN]), here + i))
            continue
        if carry:
            s = f"{carry} {s}".strip()
        else:
            carry_at = here
        if len(s.split()) < MIN_WORDS:
            carry = s
            continue
        carry = ""
        out.append((s, carry_at))
    if carry:
        if out and len(out[-1][0].split()) <= LONG_RUN:
            out[-1] = (f"{out[-1][0]} {carry}", out[-1][1])
        else:
            out.append((carry, carry_at))
    return out


def spans(text: str) -> list[str]:
    return [s for s, _ in spans_at(text)]


def chunks_at(text: str) -> list[tuple[str, int, int, int]]:
    """Passage-sized pieces: enough turns to tell a conversation from a monologue. With
    each, the range of the clip's words it covers (first, one past the last) and the number
    of its line.

    A line break is a pause in the recording (Lake starts a line after five seconds of
    silence) and no passage runs across one: what the wearer said before the film started
    is not part of the film."""
    out: list[tuple[str, int, int, int]] = []
    at = 0  # words before the sentence being read
    for ln, line in enumerate(text.splitlines()):
        first = len(out)  # this line's passages start here
        cur: list[str] = []
        n = 0
        for s in line_sentences(line):
            w = len(s.split())
            if cur and n + w > CHUNK_WORDS:
                out.append((" ".join(cur), at - n, at, ln))
                cur, n = [], 0
            if w > CHUNK_WORDS:
                words = s.split()
                for i in range(0, len(words), CHUNK_WORDS):
                    part = words[i : i + CHUNK_WORDS]
                    out.append((" ".join(part), at + i, at + i + len(part), ln))
                at += w
                continue
            cur.append(s)
            n += w
            at += w
        if cur:
            # a short tail joins the line's previous passage rather than standing alone
            if len(out) > first and n < CHUNK_WORDS // 4:
                last = out[-1]
                out[-1] = (f"{last[0]} {' '.join(cur)}", last[1], at, ln)
            else:
                out.append((" ".join(cur), at - n, at, ln))
    return out


def chunks(text: str) -> list[str]:
    return [c[0] for c in chunks_at(text)]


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
        self.disk: Path | None = None

    def load_cache(self, path: Path) -> None:
        """Keep vectors between runs (--cache FILE): a retrain then takes seconds."""
        import pickle

        self.disk = path
        if path.exists():
            self.cache = pickle.loads(path.read_bytes())

    def save_cache(self) -> None:
        import pickle

        if self.disk:
            self.disk.write_bytes(pickle.dumps(self.cache))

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


class BagOfWords:
    """The baseline (--features bow): TF-IDF over words and word pairs, in place of the
    embedder. The vocabulary is taken from the training rows only."""

    def __init__(self, texts: list[str], dims: int = 8192):
        from sklearn.feature_extraction.text import TfidfVectorizer

        self.v = TfidfVectorizer(lowercase=True, ngram_range=(1, 2), min_df=2, max_features=dims,
                                 sublinear_tf=True, token_pattern=r"(?u)\b\w[\w']*\b")
        self.v.fit(texts)
        self.cache: dict[str, np.ndarray] = {}
        self.disk = None

    def save_cache(self) -> None:
        pass

    def embed(self, texts: list[str], batch: int = 0) -> np.ndarray:
        if not texts:
            return np.zeros((0, 1), np.float32)
        return self.v.transform(texts).toarray().astype(np.float32)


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


# Sentences taken from the real windows as "not a reminder, idea, research or list".
SPAN_NEG = 600
# Share of each class's weight that goes to the real-corpus rows, when a head has both
# kinds. Lake's own rows are few and say what the labels mean (a remark alone is not a
# conversation, a weather forecast is media); the real rows are many and say what real
# speech looks like. Without a fixed share the many would outvote the few.
EXT_SHARE = {"passage": 0.5, "span": 0.25}


def is_external(group: str) -> bool:
    return group.startswith("x:")


def row_weights(y, groups, share: float):
    """Class-balanced weights, the real-corpus rows holding `share` of each class."""
    y = np.asarray(y)
    ext = np.array([is_external(g) for g in groups])
    w = np.zeros(len(y))
    for cls in (0, 1):
        c = y == cls
        a, b = c & ext, c & ~ext
        if a.any() and b.any():
            w[a] = share / a.sum()
            w[b] = (1 - share) / b.sum()
        elif c.any():
            w[c] = 1.0 / c.sum()
    return w * len(y) / w.sum()


def build_training(segments, dialogues, massive, external=()):
    """Rows of (text, {label: 0/1} for the labels the row speaks to, group). Rows of one
    group (one film, one evening) stay on one side of every cross-validation fold."""
    span_rows: list[tuple[str, dict[str, int], str]] = []
    passage_rows: list[tuple[str, dict[str, int], str]] = []
    # Real conversations and film dialogue (external.py). They say what a conversation and
    # a film are. Their sentences are also what a reminder, an idea, a research request and
    # a list are not: people at dinner say "what if" and "I'll get it" all evening, and
    # without these the span heads called a quarter of real conversations an idea.
    pool = []
    for i, (text, labels) in enumerate(external):
        for c in chunks(text):
            passage_rows.append((c, dict(labels), f"x:{i}"))
        pool += [(s, f"x:{i}") for s in spans(text) if len(s.split()) >= MIN_WORDS]
    for s_, g in random.Random(5).sample(pool, min(len(pool), SPAN_NEG)):
        span_rows.append((s_, {l: 0 for l in SPAN_HEADS}, g))
    for text, labels in segments:
        for t in variants(text):
            span_rows.append((t, span_targets(labels), text))
            # a single remark is neither a conversation nor (unless marked) media
            passage_rows.append((t, {l: int(l in labels) for l in PASSAGE_LABELS}, text))
    for b in dialogues:
        for variant in variants(b["text"]):
            for c in chunks(variant):
                passage_rows.append((c, {l: int(l in b["labels"]) for l in PASSAGE_LABELS}, b["id"]))
            for s in spans(variant):
                # A block's span labels are known only where the block has none of them;
                # a block marked "reminder" has one reminder sentence among many.
                y = {l: 0 for l in SPAN_HEADS if l not in today(b["labels"])}
                if y:
                    span_rows.append((s, y, b["id"]))
    # Monologues: two to four remarks by one speaker in a row. Neither a conversation nor
    # media, whatever they are about. Without these the passage heads learn that any
    # several sentences are a conversation.
    rng = random.Random(3)
    solo = [(t, l) for t, l in segments if not (l & set(PASSAGE_LABELS))]
    for i in range(len(solo)):
        k = rng.randint(2, 4)
        picked = rng.sample(solo, k)
        text = " ".join(t for t, _ in picked)
        passage_rows.append((text, {"conversation": 0, "media": 0}, f"solo{i}"))
    for text, labels, _ in massive:
        span_rows.append((text, span_targets(labels), text))
    return span_rows, passage_rows


HIDDEN = 0  # 0 = logistic heads; >0 = one hidden layer of this many ReLU units


class Head:
    """A label's scorer: logistic regression, or a one-hidden-layer MLP."""

    def __init__(self, X, y, C, weight=None):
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
            self.w, self.b = fit_logreg(X, y, C, weight)

    def __call__(self, X):
        if HIDDEN:
            return self.mlp.predict_proba((X - self.mu) / self.sd)[:, 1]
        return sigmoid(X @ self.w + self.b)


def fit_logreg(X, y, C, weight=None):
    from sklearn.linear_model import LogisticRegression

    m = LogisticRegression(C=C, max_iter=5000, class_weight=None if weight is not None else "balanced")
    m.fit(X, y, sample_weight=weight)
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


# The passage heads have thousands of real rows and want a loose fit (film against real
# talk, out of fold: 3.6% false alarms at 95% recall with C=4, 1.4% with C=30); the span
# heads have a few hundred rows of their own and keep the tighter one.
PASSAGE_C = 30.0


def train_heads(emb: Embedder, span_rows, passage_rows, C: float, folds: int = 5, seed: int = 7):
    """The heads, and each label's out-of-fold predictions (which pick its threshold).
    A group's rows share a fold: a film is never scored by a head that saw its other scenes."""
    heads = {}
    oof = {}
    for label in HEADS:
        rows = span_rows if label in SPAN_HEADS else passage_rows
        rows = [(t, y[label], g) for t, y, g in rows if label in y]
        X = featurize(emb, [t for t, _, _ in rows], label in PASSAGE_LABELS)
        y = np.array([v for _, v, _ in rows])
        groups = sorted({g for _, _, g in rows})
        random.Random(seed).shuffle(groups)
        fold_of = {g: i % folds for i, g in enumerate(groups)}
        fold = np.array([fold_of[g] for _, _, g in rows])
        w = row_weights(y, [g for _, _, g in rows], EXT_SHARE["span" if label in SPAN_HEADS else "passage"])
        c = C if label in SPAN_HEADS else PASSAGE_C
        pred = np.zeros(len(rows), np.float32)
        for k in range(folds):
            pred[fold == k] = Head(X[fold != k], y[fold != k], c, w[fold != k])(X[fold == k])
        heads[label] = Head(X, y, c, w)
        oof[label] = (pred, y)
    return heads, oof


def best_threshold(pred, y, beta: float = 1.0):
    """The threshold with the best F-beta over the out-of-fold predictions. beta below 1
    counts a false alarm for more than a miss."""
    best = (0.5, -1.0)
    b2 = beta * beta
    for t in np.arange(0.2, 0.95, 0.01):
        p = pred >= t
        tp = float((p & (y == 1)).sum())
        fp = float((p & (y == 0)).sum())
        fn = float((~p & (y == 1)).sum())
        f = (1 + b2) * tp / max((1 + b2) * tp + b2 * fn + fp, 1)
        if f > best[1] + 1e-9:
            best = (float(t), f)
    return best


# Media set by mistake hides the wearer's own words from every other label, so its
# threshold is chosen with a false alarm counting four times a miss (F0.5).
BETA = {"media": 0.5}


# ---------------------------------------------------------------- scoring a clip

# Media is on when the most media-like fifth of the clip is media: a film that plays for
# one minute of five counts, one odd passage in a long evening of talk does not.
MEDIA_SHARE = 0.2
# Whether words are a conversation or a film cannot be told from a handful of them: a mic
# test ("Hello, test, test, test") is neither, and "remind me to call mum", said while the
# TV is on, is not the TV. A passage needs this many words to be either.
MIN_PASSAGE_WORDS = 12


def media_score(pm, weights) -> float:
    """Mean media score of the passages that score highest, up to MEDIA_SHARE of the words."""
    need = MEDIA_SHARE * float(weights.sum())
    got = total = 0.0
    for i in np.argsort(-pm, kind="stable"):
        w = min(float(weights[i]), need - got)
        total += float(pm[i]) * w
        got += w
        if got >= need - 1e-6:
            break
    return total / max(got, 1e-6)


def score_clip(emb: Embedder, heads, text: str, thresholds=None):
    """Scores per label and the evidence for the span labels.

    Media is judged first, passage by passage. When the clip is media, every passage at or
    over the media threshold is someone else's programme: it is set aside, and every other
    label is read from what is left. So a film in the room is media and not a conversation,
    a line of its script is never the wearer's reminder, and a clip that is half film, half
    the people in the room is both. With no thresholds (fixtures of raw scores) nothing is
    set aside.
    """
    sp = spans_at(text) or [(text, 0)]
    ch = chunks_at(text) or [(text, 0, len(text.split()), 0)]
    Es = emb.embed([s for s, _ in sp])
    Ec = featurize(emb, [c[0] for c in ch], True)
    weights = np.array([c[2] - c[1] for c in ch], np.float32).clip(1)
    pm = heads["media"](Ec)
    pc = heads["conversation"](Ec)
    if thresholds is not None:
        long_enough = weights >= MIN_PASSAGE_WORDS
        pm, pc = pm * long_enough, pc * long_enough
    out = {"media": media_score(pm, weights)}
    own = np.ones(len(ch), bool)
    if thresholds is not None and out["media"] >= thresholds["media"]:
        own = pm < thresholds["media"]
        # A film does not stop for a passage and go on: in a stretch of speech without a
        # pause (a line) that is two thirds media, the rest is the same film, misheard.
        lines = np.array([c[3] for c in ch])
        for ln in set(lines.tolist()):
            here = lines == ln
            if weights[here & ~own].sum() * 3 >= weights[here].sum() * 2:
                own[here] = False
    evidence = {}
    out["conversation"] = float((pc * weights)[own].sum() / weights[own].sum()) if own.any() else 0.0
    quiet = [(c[1], c[2]) for c, keep in zip(ch, own) if not keep]
    mine = np.array([not any(a <= at < b for a, b in quiet) for _, at in sp])
    for label, p in span_scores(heads, thresholds, Es).items():
        p = np.where(mine, p, 0.0)
        i = int(p.argmax())
        out[label] = float(p[i])
        evidence[label] = sp[i][0] if mine[i] else ""
    # memory is what is left: high when nothing else is
    out["memory"] = 1.0 - max(out[l] for l in SPECIFIC)
    out["_media_words"] = quiet
    return out, evidence


def labels_of(scores, thresholds) -> set[str]:
    """The labels a clip gets: every specific one over its threshold, else memory."""
    return {l for l in SPECIFIC if scores[l] >= thresholds[l]} or {"memory"}


def wanted(c) -> tuple[set[str], set[str], bool]:
    """A clip's labels in today's four, the labels not scored for it, and whether it holds
    media. The files say idea, list and media: see `today`."""
    old = set(c["labels"])
    want = today(old) & set(SPECIFIC)
    maybe = today(c.get("maybe", set())) & set(SPECIFIC) - want
    only = c.get("only")
    if only:
        maybe |= {l for l in SPECIFIC if l not in only}
    if not want:
        want = {"memory"}
        if maybe:
            maybe.add("memory")  # it is a memory unless the unscored label applies
    return want, maybe, "media" in old


def prf(tp, fp, fn):
    p = tp / max(tp + fp, 1)
    r = tp / max(tp + fn, 1)
    f = 2 * p * r / max(p + r, 1e-9)
    return p, r, f


def evaluate(emb, heads, thresholds, clips, title, show_errors=False):
    """The four labels, and apart from them "media": whether a clip that holds TV or film
    had any of it set aside (not a label, so not in the F1 or in "exactly right")."""
    stats = {l: [0, 0, 0] for l in LABELS + ["media"]}
    exact = 0
    errors = []
    times = []
    for c in clips:
        t0 = time.perf_counter()
        if emb.disk is None:
            emb.cache.clear()  # so the time is what a clip costs, not a cache hit
        scores, ev = score_clip(emb, heads, c["text"], thresholds)
        times.append(time.perf_counter() - t0)
        want, maybe, media = wanted(c)
        got = labels_of(scores, thresholds) - maybe
        if not got and "memory" not in maybe:
            got = {"memory"}  # only unscored labels fired: for the scored ones it is a memory
        marks = [(l, l in got, l in want) for l in LABELS if l not in maybe]
        if c.get("only") is None or "media" in c["only"]:
            marks.append(("media", scores["media"] >= thresholds["media"], media))
        for l, g, w in marks:
            if g and w:
                stats[l][0] += 1
            elif g:
                stats[l][1] += 1
            elif w:
                stats[l][2] += 1
        if got == want - maybe:
            exact += 1
        else:
            errors.append((c["id"], sorted(want), sorted(got), {k: round(scores[k], 2) for k in SPECIFIC + ["media"]}, c["note"]))
    res = {"title": title, "n": len(clips), "exact": exact / max(len(clips), 1), "labels": {}}
    tps = fps = fns = 0
    for l, (tp, fp, fn) in stats.items():
        p, r, f = prf(tp, fp, fn)
        res["labels"][l] = {"precision": p, "recall": r, "f1": f, "support": tp + fn, "fp": fp}
        if l in LABELS:
            tps, fps, fns = tps + tp, fps + fp, fns + fn
    res["micro_f1"] = prf(tps, fps, fns)[2]
    res["macro_f1"] = statistics.mean([v["f1"] for l, v in res["labels"].items() if v["support"] > 0 and l in LABELS] or [0.0])
    res["ms_median"] = 1000 * statistics.median(times)
    res["ms_p95"] = 1000 * sorted(times)[int(0.95 * (len(times) - 1))]
    print(f"\n== {title}: {len(clips)} clips, exact {res['exact']:.1%}, micro F1 {res['micro_f1']:.3f}, macro F1 {res['macro_f1']:.3f}, "
          f"{res['ms_median']:.1f} ms median, {res['ms_p95']:.1f} ms p95")
    for l, v in res["labels"].items():
        if v["support"] or stats[l][1]:
            name = l if l in LABELS else "(media parts)"
            print(f"   {name:13s} P {v['precision']:.2f}  R {v['recall']:.2f}  F1 {v['f1']:.2f}  (n={v['support']}, fp={stats[l][1]})")
    if show_errors:
        for e in errors:
            print("   x", e)
    res["errors"] = errors
    return res


def evaluate_spans(heads, thresholds, emb, rows, title):
    """Single utterances (MASSIVE): only the span labels apply."""
    stats = {l: [0, 0, 0] for l in SPAN_LABELS}
    X = emb.embed([t for t, _, _ in rows])
    for label, p in span_scores(heads, thresholds, X).items():
        p = p >= thresholds[label]
        y = np.array([label in today(labels) for _, labels, _ in rows])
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
    ap.add_argument("--cache", type=Path, help="keep the embedder's vectors in this file between runs (timings then mean nothing)")
    ap.add_argument("--external", type=Path, help="corpora fetched by external.py: evaluate on them")
    ap.add_argument("--external-train", type=int, default=0, help="and train on up to N windows of each corpus's training half")
    ap.add_argument("--features", choices=["embedder", "bow"], default="embedder", help="bow: the bag-of-words baseline (nothing is written)")
    ap.add_argument("--dataset", type=Path, help="a file from `lake dataset`: score your own clips against the labels in it")
    a = ap.parse_args()
    global USE_SHAPE, HIDDEN, PASSAGE_FROM_SPANS
    PASSAGE_FROM_SPANS = not a.chunk_vectors
    HIDDEN = a.hidden
    USE_SHAPE = not a.no_shape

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
    if a.features == "bow":
        if a.out or a.fixtures:
            sys.exit("--features bow is a comparison: it writes no heads and no fixtures")
        emb = BagOfWords([t for t, _, _ in span_rows + passage_rows])
    else:
        emb = Embedder(a.embedder, a.prefix, a.pooling)
        if a.cache:
            emb.load_cache(a.cache)
    print(f"training rows: {len(span_rows)} span, {len(passage_rows)} passage ({len(massive_train)} from MASSIVE)")

    t0 = time.time()
    heads, oof = train_heads(emb, span_rows, passage_rows, a.C)
    thresholds = {}
    print("\nout-of-fold (training data, used to pick thresholds):")
    for l in HEADS:
        t, f1 = best_threshold(*oof[l], BETA.get(l, 1.0))
        thresholds[l] = round(t, 2)
        print(f"   {l:13s} threshold {t:.2f}  OOF F{BETA.get(l, 1.0):g} {f1:.3f}")
    print(f"trained in {time.time() - t0:.1f} s")

    clips = load_blocks(HERE / "data" / "eval-clips.txt")
    report = {"embedder": a.embedder_id, "features": a.features, "C": a.C, "thresholds": thresholds}
    if a.dataset:
        own = []
        for line in a.dataset.read_text().splitlines():
            if line.strip():
                r = json.loads(line)
                if r.get("text", "").strip():
                    own.append({"id": r["id"], "labels": set(r.get("labels", [])), "maybe": set(r.get("maybe", [])),
                                "note": r.get("title", ""), "text": r["text"]})
        report["eval_dataset"] = evaluate(emb, heads, thresholds, own, f"your own clips ({a.dataset.name})", a.errors)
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
        for name, rows in external.evaluation(a.external).items():
            # Conversations: nobody labelled their sentences, so only the two passage labels
            # are scored. Films: every label is scored, since nothing in a film is the wearer's.
            only = None if name == "films" else {"conversation", "media"}
            # a film is a memory: nothing in it is the wearer's conversation, reminder or research
            clips_x = [{"id": f"{name}{i}", "labels": set(l), "only": only, "note": "", "text": t} for i, (t, l) in enumerate(rows)]
            report[f"eval_{name}"] = evaluate(emb, heads, thresholds, clips_x, f"{name}: real speech", False)
    if a.dev_only:
        emb.save_cache()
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
        # pauses: a remark, then a film (what a line break is for)
        film = next(c["text"] for c in clips if "tv drama" in c["note"])
        texts += [f"Remind me to call the dentist tomorrow.\n{film}", f"{film}\nOkay.\nYes. No.\n{film}\nBye."]
        rows = [{"text": t, "spans": spans(t), "chunks": chunks(t), "shapes": [shape(c) for c in chunks(t)]} for t in texts]
        (fx / "text.json").write_text(json.dumps(rows, ensure_ascii=False) + "\n")
        sc = []
        for c in clips:
            s_, _ = score_clip(emb, heads, c["text"], thresholds)
            sc.append({"id": c["id"], "text": c["text"], "scores": {k: round(v, 6) for k, v in s_.items() if k in LABELS + ["media"]},
                       "media_words": s_["_media_words"]})
        (fx / "scores.json").write_text(json.dumps(sc, ensure_ascii=False) + "\n")
        print(f"wrote {fx}/text.json ({len(rows)} texts) and scores.json ({len(sc)} clips)")
    if a.out:
        data = {
            "version": 3,
            "embedder": a.embedder_id,
            "prefix": a.prefix,
            "pooling": a.pooling,
            "dims": int(emb.embed(["x"]).shape[1]),
            "shape_dims": SHAPE_DIMS if USE_SHAPE else 0,
            "span": {"long_run": LONG_RUN, "run_win": RUN_WIN, "run_step": RUN_STEP, "min_words": MIN_WORDS,
                     "chunk_words": CHUNK_WORDS, "max_tokens": MAX_TOKENS, "media_share": MEDIA_SHARE,
                     "min_passage_words": MIN_PASSAGE_WORDS},
            "labels": [
                {
                    "id": l,
                    "scope": "span" if l in SPAN_HEADS else "passage",
                    "threshold": thresholds[l],
                    "bias": round(heads[l].b, 6),
                    "weights": [round(float(x), 6) for x in heads[l].w],
                }
                for l in HEADS
            ],
        }
        a.out.write_text(json.dumps(data, separators=(",", ":")) + "\n")
        print(f"\nwrote {a.out}")
    emb.save_cache()
    if a.report:
        a.report.write_text(json.dumps(report, indent=1, default=list))


if __name__ == "__main__":
    main()
