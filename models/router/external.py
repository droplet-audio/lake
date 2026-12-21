"""Real conversations from two openly licensed corpora, cut into Droplet-sized windows.

Lake's own training and evaluation text was written for Lake. These windows are not: they
are transcripts of people actually talking, so they test whether the conversation label
holds up on speech nobody wrote with the router in mind, and they teach the passage heads
what long, untidy, real turns look like.

- AMI Meeting Corpus (CC BY 4.0, University of Edinburgh and partners), as cleaned in
  QMSum (Yale LILY) and pszemraj/qmsum-cleaned (Apache-2.0). Design meetings, four people.
- Taskmaster-1 spoken dialogues (CC BY 4.0, Google): two people on the phone booking
  tickets, rides, coffee and car repairs.

`python3 models/router/external.py fetch DIR` downloads the files (about 42 MB) into DIR.
Training uses the corpora's training meetings and four in five Taskmaster dialogues; the
evaluation uses the test meetings and the remaining dialogues, so no conversation is in both.
Only the conversation and media labels are learned or scored from these windows: the
speakers here do say "what if" and "I'll send it" in passing, and nobody has labelled that.
"""

from __future__ import annotations

import hashlib
import json
import random
import re
import sys
import urllib.request
from pathlib import Path

QMSUM = "https://huggingface.co/datasets/pszemraj/qmsum-cleaned/resolve/{rev}/no-prefix/{split}-00000-of-00001.parquet"
QMSUM_REV = "main"
TASKMASTER = "https://raw.githubusercontent.com/google-research-datasets/Taskmaster/{rev}/TM-1-2019/woz-dialogs.json"
TASKMASTER_REV = "master"

AMI_ROLES = re.compile(r"(?:^|\s)(?:Project Manager|Marketing|User Interface|Industrial Designer)\s*:\s*")
MARKUP = re.compile(r"\{[a-z]+\}|\[[a-z ]+\]")


def fetch(dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    for split in ("train", "test"):
        url = QMSUM.format(rev=QMSUM_REV, split=split)
        urllib.request.urlretrieve(url, dest / f"qmsum-{split}.parquet")
    urllib.request.urlretrieve(TASKMASTER.format(rev=TASKMASTER_REV), dest / "woz.json")
    print(f"fetched into {dest}")


def _clean(text: str) -> str:
    text = MARKUP.sub(" ", text)
    text = re.sub(r"\s+([,.?!])", r"\1", text)
    return re.sub(r"\s+", " ", text).strip()


def _windows(turns: list[str], rng: random.Random, n: int, lo: int = 40, hi: int = 260) -> list[str]:
    """`n` windows of consecutive turns, each lo..hi words, starting at a turn."""
    out = []
    if len(turns) < 3:
        return out
    for _ in range(n * 4):
        if len(out) >= n:
            break
        start = rng.randrange(0, len(turns) - 2)
        target = rng.randint(lo, hi)
        words: list[str] = []
        k = start
        while k < len(turns) and len(words) < target:
            words += turns[k].split()
            k += 1
        if len(words) >= lo and k - start >= 3:
            out.append(" ".join(words[:hi]))
    return out


def ami(dest: Path, split: str, per_meeting: int, seed: int) -> list[str]:
    import pandas as pd

    df = pd.read_parquet(dest / f"qmsum-{split}.parquet")
    rng = random.Random(seed)
    seen = set()
    out = []
    for text in df["input"]:
        if not AMI_ROLES.search(text[:400]):
            continue  # parliament and ICSI rows: other speech, other licences
        # Several QMSum rows quote the same meeting; take each opening once.
        key = text[:200]
        if key in seen:
            continue
        seen.add(key)
        turns = [_clean(t) for t in AMI_ROLES.split(text)]
        turns = [t for t in turns if t]
        out += _windows(turns, rng, per_meeting)
    return out


def taskmaster(dest: Path, held_out: bool, per_dialogue: int, seed: int, limit: int) -> list[str]:
    dialogues = json.loads((dest / "woz.json").read_text())
    rng = random.Random(seed)
    out = []
    for d in dialogues:
        h = int(hashlib.sha1(d["conversation_id"].encode()).hexdigest(), 16) % 5
        if (h == 0) != held_out:
            continue
        turns = [_clean(u["text"]) for u in d["utterances"]]
        out += _windows([t for t in turns if t], rng, per_dialogue, lo=30, hi=160)
        if len(out) >= limit:
            break
    return out[:limit]


def training(dest: Path, per_corpus: int) -> list[str]:
    """Up to `per_corpus` windows from each corpus. Kept small next to Lake's own rows: a
    flood of meetings teaches the passage heads that all speech is a conversation, and the
    media head loses TV drama and radio to it."""
    a = ami(dest, "train", 2, 11)
    random.Random(13).shuffle(a)
    return a[:per_corpus] + taskmaster(dest, False, 1, 12, per_corpus)


def evaluation(dest: Path) -> dict[str, list[str]]:
    return {"ami": ami(dest, "test", 3, 21), "taskmaster": taskmaster(dest, True, 1, 22, 150)}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "fetch":
        fetch(Path(sys.argv[2]))
    elif len(sys.argv) == 3 and sys.argv[1] == "show":
        ev = evaluation(Path(sys.argv[2]))
        tr = training(Path(sys.argv[2]), 10_000)
        print({k: len(v) for k, v in ev.items()}, "train", len(tr))
        for k, v in ev.items():
            print(f"--- {k}\n" + "\n\n".join(v[:2]))
    else:
        sys.exit("usage: external.py fetch DIR | show DIR")
