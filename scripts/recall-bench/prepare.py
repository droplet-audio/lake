"""Test sets for the recall benchmark: real recordings cut into clips of 150 s
(a Droplet press keeps up to 300 s), each with its human transcript.

  prepare.py [conversations] [videos] [meetings]

Reads what bench.sh downloaded into $BENCH/data/<set>/ and writes $BENCH/<set>/:

  clips/<recording>-<n>.flac   the audio as published (rate and channels untouched)
  reference.json               per clip: the human transcript's lines with their times
  questions.json               the searches of sets/<set>/, placed inside their clips
  lines.json                   the whole transcript of each recording (to place the searches again)

The audio is cut once; a later run only places the searches again.

- conversations: the Santa Barbara Corpus of Spoken American English (60 everyday
  conversations, UC Santa Barbara, CC BY-ND 3.0), as packaged on Hugging Face in
  dklement/SBCSAE. The first 10 minutes of each recording.
- videos: 50 Creative Commons YouTube videos whose captions were typed by their
  uploaders, from YODAS2 (espnet/yodas2.1, subset en000, CC BY 4.0); the ids are
  in sets/videos/videos.txt. The first 7.5 minutes of each.
- meetings: 236 meetings of three to eight people, each on a topic of its own,
  from the NOTSOFAR-1 recorded meeting dataset (Microsoft, CC BY 4.0), as
  published on Hugging Face in microsoft/NOTSOFAR; the ids are in
  sets/meetings/meetings.txt. One room microphone (the device `sc_meetup_0`), the
  first 5 minutes of each.

A clip with fewer than 60 transcribed words is left out. Nothing this writes
belongs in the repository: recordings and transcripts stay in $BENCH.
"""
import glob, io, json, math, os, re, sys, tarfile
import pyarrow.parquet as pq, soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from recall import MOMENT, STOP, words

BENCH = os.environ.get("BENCH", os.path.expanduser("~/.cache/lake-recall-bench"))
CLIP = 150.0


def clean(text):
    """A transcript line without what cannot be heard as words: notes in brackets (laughter,
    unclear speech), names replaced by a pseudonym (marked ~, and filtered out of the audio)
    and words cut off mid-way (a trailing hyphen)."""
    text = re.sub(r"<[^>]*>|\[[^\]]*\]|\([^)]*\)", " ", text)
    return " ".join(w for w in text.split() if not w.startswith("~") and not re.search(r"-[.,?!]?$", w))


def conversations():
    """(id, samples, rate, lines) of every recording, its first 600 s."""
    for path in sorted(glob.glob(os.path.join(BENCH, "data", "conversations", "*.parquet"))):
        for batch in pq.ParquetFile(path, buffer_size=4 << 20).iter_batches(batch_size=1, columns=["id", "audio", "segments"]):
            row = batch.to_pylist()[0]
            with sf.SoundFile(io.BytesIO(row["audio"]["bytes"])) as f:
                rate = f.samplerate
                x = f.read(frames=int(600 * rate), dtype="int16")
            s = row["segments"]
            yield row["id"], x, rate, [(round(a, 2), round(b, 2), t) for a, b, t in zip(s["start"], s["end"], s["transcript"])]


def videos():
    """(id, samples, rate, lines) of the videos in sets/videos/videos.txt, the first 450 s of each."""
    keep = set(open(os.path.join(HERE, "sets", "videos", "videos.txt")).read().split())
    lines = {}
    for path in sorted(glob.glob(os.path.join(BENCH, "data", "videos", "*.json"))):
        for v in json.load(open(path, encoding="utf-8")):
            if v["audio_id"] in keep:
                got = []
                for key, text in v["text"].items():  # the key ends in -<line>-<start>-<end>, in hundredths of a second
                    m = re.match(r".*-(\d{5})-(\d{8})-(\d{8})$", key)
                    if m:
                        got.append((int(m.group(2)) / 100, int(m.group(3)) / 100, " ".join(text.split())))
                lines[v["audio_id"]] = sorted(got)
    for path in sorted(glob.glob(os.path.join(BENCH, "data", "videos", "*.tar.gz"))):
        with tarfile.open(path, "r|gz") as tar:  # read in memory, nothing is unpacked to disk
            for member in tar:
                vid = os.path.basename(member.name)[:-4]
                if member.isfile() and vid in lines:
                    with sf.SoundFile(io.BytesIO(tar.extractfile(member).read())) as f:
                        yield vid, f.read(frames=int(450 * f.samplerate), dtype="int16"), f.samplerate, lines[vid]


def meetings():
    """(id, samples, rate, lines) of the meetings in sets/meetings/meetings.txt, the first 300 s of each."""
    for path in open(os.path.join(HERE, "sets", "meetings", "meetings.txt")).read().split():
        file = os.path.join(BENCH, "data", "meetings", path.rsplit("/", 1)[-1])
        said = json.load(open(file + ".json", encoding="utf-8"))  # one entry per stretch of one speaker; a note to the transcribers starts with #
        lines = [(round(float(s["start_time"]), 2), round(float(s["end_time"]), 2), re.sub(r"#\S+", " ", s["text"])) for s in said]
        with sf.SoundFile(file + ".wav") as f:
            yield os.path.basename(file), f.read(frames=int(300 * f.samplerate), dtype="int16"), f.samplerate, lines


def cut(name, recordings):
    out = os.path.join(BENCH, name)
    os.makedirs(os.path.join(out, "clips"), exist_ok=True)
    reference, lines_of = {}, {}
    for rid, x, rate, lines in recordings:
        kept = len(x) / rate
        lines = sorted((l for l in lines if l[0] < kept), key=lambda l: (l[0], l[1]))
        lines_of[rid] = lines
        said = []  # per line: its words, each with a time (spread evenly inside the line)
        for s, e, text in lines:
            ws = words(clean(text))
            said.append([(s + (e - s) * i / len(ws), w) for i, w in enumerate(ws)])
        for k in range(math.ceil(kept / CLIP)):
            a, b = k * CLIP, (k + 1) * CLIP
            segments = []
            for (s, e, _), ws in zip(lines, said):
                inside = [i for i, (t, _) in enumerate(ws) if a <= t < b]
                if inside:  # a line that crosses the cut is split at it
                    i, j, n = inside[0], inside[-1] + 1, len(ws)
                    segments.append({"start": s + (e - s) * i / n - a, "end": s + (e - s) * j / n - a, "text": " ".join(w for _, w in ws[i:j])})
            if sum(len(g["text"].split()) for g in segments) < 60:
                continue
            file = f"{rid}-{k}.flac"
            path = os.path.join(out, "clips", file)
            if not os.path.exists(path):
                sf.write(path + ".part", x[int(a * rate): int(b * rate)], rate, format="FLAC")
                os.replace(path + ".part", path)
            reference[file] = {"seconds": CLIP, "segments": segments}
        print(f"  {rid}: {kept:.0f} s", flush=True)
    if not reference:
        raise SystemExit(f"no recordings in {BENCH}/data/{name}: bench.sh downloads them")
    json.dump(lines_of, open(os.path.join(out, "lines.json"), "w", encoding="utf-8"))
    json.dump(reference, open(os.path.join(out, "reference.json"), "w", encoding="utf-8"))


def place(name, reference, lines_of):
    """The searches of sets/<name>/ as questions.json wants them: inside a clip, with the answer
    read from the transcript (the repository holds only where it is: a line and a word range)."""
    here = os.path.join(HERE, "sets", name)
    out, echoes = [], 0
    for d in json.load(open(os.path.join(here, "described.json"), encoding="utf-8")):
        k = int(d["t"] // CLIP)
        out.append({"kind": "described", "clip": f"{d['rec']}-{k}.flac", "start": d["t"] - k * CLIP, "end": d["t"] + MOMENT - k * CLIP, "ask": d["q"]})
    for d in json.load(open(os.path.join(here, "details.json"), encoding="utf-8")):
        s, e, text = next(l for l in lines_of[d["rec"]] if abs(l[0] - d["t"]) < 0.005 and abs(l[1] - d["e"]) < 0.005)
        k = int(s // CLIP)
        answer = words(clean(text))[d["words"][0]: d["words"][1]]
        asked = set(words(d["ask"])) | set(words(d["key"]))
        if not answer or any(w in asked for w in answer if w not in STOP and len(w) > 2):
            raise SystemExit(f"details.json: the question for {d['rec']} at {d['t']} gives its answer away, or points at nothing")
        out.append({"kind": "detail", "clip": f"{d['rec']}-{k}.flac", "start": s - k * CLIP, "end": e - k * CLIP, "ask": d["ask"], "key": d["key"], "answer": " ".join(answer)})
    for q in out:
        if q["clip"] not in reference:
            raise SystemExit(f"sets/{name}: a question points at {q['clip']}, which is not a clip")
        heard = " " + " ".join(w for g in reference[q["clip"]]["segments"] for w in g["text"].split()) + " "
        for phrase in (q["ask"], q.get("key", "")):  # the phrases are ours: none may repeat the transcript
            ws = words(phrase)
            echoes += any(" " + " ".join(ws[i: i + 5]) + " " in heard for i in range(len(ws) - 4))
    if echoes:
        raise SystemExit(f"sets/{name}: {echoes} phrases repeat five words in a row of a transcript; reword them")
    return out


if __name__ == "__main__":
    for name in sys.argv[1:] or ["conversations", "videos", "meetings"]:
        out = os.path.join(BENCH, name)
        if not os.path.exists(os.path.join(out, "reference.json")):  # cut once; delete the folder to cut again
            cut(name, {"conversations": conversations, "videos": videos, "meetings": meetings}[name]())
        reference, lines_of = (json.load(open(os.path.join(out, f), encoding="utf-8")) for f in ("reference.json", "lines.json"))
        questions = place(name, reference, lines_of)
        json.dump(questions, open(os.path.join(out, "questions.json"), "w", encoding="utf-8"), indent=0)
        print(f"{name}: {len(reference)} clips, {len(questions)} hand-written questions in {out}")
