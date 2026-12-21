"""Real speech from four corpora, cut into Droplet-sized windows.

Lake's own training and evaluation text was written for Lake. These windows are not: they
are transcripts of people actually talking and of films, so they test whether the labels
hold up on speech nobody wrote with the router in mind, and they teach the passage heads
the one thing written examples cannot: how a film scene differs from people in a room.

Conversations (conversation, not media):
- AMI Meeting Corpus (CC BY 4.0, University of Edinburgh and partners), as cleaned in
  QMSum (Yale LILY) and pszemraj/qmsum-cleaned (Apache-2.0). Design meetings, four people.
- Taskmaster-1 spoken dialogues (CC BY 4.0, Google): two people on the phone booking
  tickets, rides, coffee and car repairs.
- CHiME-6 transcriptions (CC BY 4.0, University of Sheffield and partners): friends
  cooking and eating dinner at home, four people, twenty evenings.

Film and TV (media, not conversation):
- Cornell Movie-Dialogs Corpus (Danescu-Niculescu-Mizil and Lee, 2011): the dialogue of
  617 films. The films' text belongs to their owners; the corpus is distributed for
  research. Nothing of it is stored in this repository: the windows are fetched, used to fit
  six rows of numbers (heads.json), and discarded.

`python3 models/router/external.py fetch DIR` downloads the files (about 65 MB) into DIR.
Every split is by meeting, dialogue, evening or film, so nothing is on both sides: training
uses the corpora's training meetings and evenings and four in five dialogues and films; the
evaluation uses the rest. From conversations only conversation and media are learned or
scored (the speakers do say "what if" and "I'll send it" in passing, and nobody has labelled
that); their sentences, and the films', also serve as examples of what is not a reminder,
an idea, a research request or a list, which a few mislabelled sentences do not disturb.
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
CHIME6 = "https://huggingface.co/datasets/chimechallenge/chime6/resolve/{rev}/data/CHiME6_transcriptions.tar.gz"
CHIME6_REV = "main"
CORNELL = "https://huggingface.co/datasets/spawn99/CornellMovieDialogCorpus/resolve/{rev}/data/movie_lines-00000-of-00001.parquet"
CORNELL_REV = "main"

AMI_ROLES = re.compile(r"(?:^|\s)(?:Project Manager|Marketing|User Interface|Industrial Designer)\s*:\s*")
MARKUP = re.compile(r"\{[a-z]+\}|\[[a-z ]+\]")


def fetch(dest: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    for split in ("train", "test"):
        url = QMSUM.format(rev=QMSUM_REV, split=split)
        urllib.request.urlretrieve(url, dest / f"qmsum-{split}.parquet")
    urllib.request.urlretrieve(TASKMASTER.format(rev=TASKMASTER_REV), dest / "woz.json")
    urllib.request.urlretrieve(CORNELL.format(rev=CORNELL_REV), dest / "cornell.parquet")
    tar = dest / "chime6.tar.gz"
    urllib.request.urlretrieve(CHIME6.format(rev=CHIME6_REV), tar)
    import tarfile

    out = dest / "chime6"
    out.mkdir(exist_ok=True)
    with tarfile.open(tar) as t:
        for m in t.getmembers():
            # only the transcripts, flattened to chime6/<split>-<session>.json
            parts = Path(m.name).parts
            if m.isfile() and m.name.endswith(".json") and len(parts) >= 2:
                data = t.extractfile(m).read()
                (out / f"{parts[-2]}-{parts[-1]}").write_bytes(data)
    tar.unlink()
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
        turns = [_spoken(_clean(t)) for t in AMI_ROLES.split(text)]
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


FILLER = re.compile(r"(?i)\b(uh|um|uhm|erm|er|mhm|mm-hmm|uh-huh|hmm)\b[,.]?")
CUT_OFF = re.compile(r"\b\w+-(?=\s|$)")  # "the ge- the gears"


def _spoken(text: str) -> str:
    """A transcriber's line as the recogniser would give it: no noise marks, no fillers, no
    cut-off words (Parakeet writes none of them), no shouting capitals."""
    text = re.sub(r"\[[^\]]*\]|<[^>]*>", " ", text).replace("--", " ")
    text = FILLER.sub(" ", CUT_OFF.sub(" ", text))
    letters = [c for c in text if c.isalpha()]
    if letters and sum(c.isupper() for c in letters) > 0.6 * len(letters):
        text = text.capitalize()
    text = re.sub(r"\s+([,.?!])", r"\1", text)
    text = re.sub(r"^[,.\s]+", "", text)
    return re.sub(r"\s+", " ", text).strip()


def chime6(dest: Path, held_out: bool, per_evening: int, seed: int) -> list[str]:
    rng = random.Random(seed)
    out = []
    for f in sorted((dest / "chime6").glob("*.json")):
        if (not f.name.startswith("train-")) != held_out:
            continue
        rows = sorted(json.loads(f.read_text()), key=lambda r: r["start_time"])
        turns = []
        for r in rows:
            t = _spoken(r["words"])
            if t:
                # the transcribers ended few turns with a stop; the recogniser ends them all
                t = t if t[-1] in ".?!" else t + "."
                turns.append(t[0].upper() + t[1:])
        out += _windows(turns, rng, per_evening, lo=30)
    return out


def films(dest: Path, held_out: bool, per_film: int, seed: int) -> list[str]:
    import pandas as pd

    df = pd.read_parquet(dest / "cornell.parquet")
    df["n"] = df["lineID"].str[1:].astype(int)
    rng = random.Random(seed)
    out = []
    for film, lines in df.sort_values("n").groupby("movieID", sort=True):
        h = int(hashlib.sha1(film.encode()).hexdigest(), 16) % 5
        if (h == 0) != held_out:
            continue
        turns = [_spoken(str(u)) for u in lines["utterance"]]
        out += _windows([t for t in turns if t], rng, per_film, lo=30)
    return out


TALK = {"conversation": 1, "media": 0}
FILM = {"conversation": 0, "media": 1}


def training(dest: Path, per_corpus: int) -> list[tuple[str, dict[str, int]]]:
    """Up to `per_corpus` windows from each corpus, with what they are."""
    a = ami(dest, "train", max(2, per_corpus // 60), 11)
    random.Random(13).shuffle(a)
    c = chime6(dest, False, max(25, per_corpus // 12), 14)
    random.Random(15).shuffle(c)
    talk = a[:per_corpus] + taskmaster(dest, False, 1, 12, per_corpus) + c[:per_corpus]
    # as many film windows as conversations, so neither side sets the head's bias
    f = films(dest, False, max(1, len(talk) // 400), 16)
    random.Random(17).shuffle(f)
    return [(t, TALK) for t in talk] + [(t, FILM) for t in f[: len(talk)]]


def evaluation(dest: Path) -> dict[str, list[tuple[str, set[str]]]]:
    """Held-out windows by corpus, each with its labels. "mixed" is a film playing after
    the wearer's company has spoken: both labels, and the film must not hide the people."""
    c = chime6(dest, True, 55, 23)
    random.Random(24).shuffle(c)
    f = films(dest, True, 2, 25)
    random.Random(26).shuffle(f)
    rng = random.Random(27)
    mixed = []
    for talk, film in zip(c[150:210], f[150:210]):
        both = [" ".join(talk.split()[:130]), " ".join(film.split()[:130])]
        rng.shuffle(both)
        mixed.append(" ".join(b if b[-1] in ".?!" else b + "." for b in both))
    return {
        "ami": [(t, {"conversation"}) for t in ami(dest, "test", 3, 21)],
        "taskmaster": [(t, {"conversation"}) for t in taskmaster(dest, True, 1, 22, 150)],
        "chime6": [(t, {"conversation"}) for t in c[:150]],
        "films": [(t, {"media"}) for t in f[:150]],
        "mixed": [(t, {"conversation", "media"}) for t in mixed],
    }


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "fetch":
        fetch(Path(sys.argv[2]))
    elif len(sys.argv) == 3 and sys.argv[1] == "show":
        ev = evaluation(Path(sys.argv[2]))
        tr = training(Path(sys.argv[2]), 10_000)
        print({k: len(v) for k, v in ev.items()}, "train", len(tr))
        for k, v in ev.items():
            print(f"--- {k}\n" + "\n\n".join(t for t, _ in v[:2]))
    else:
        sys.exit("usage: external.py fetch DIR | show DIR")
