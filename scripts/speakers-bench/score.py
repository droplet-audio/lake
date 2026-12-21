"""Diarization error rate of `lake speakers --rttm` on the evaluation set.

  score.py [prefix ...]      e.g. score.py ami vox      or      score.py short12

No collar, overlapped speech scored (pyannote.metrics), the strictest of the
usual settings. Prints one line per group and the total; --files lists each.
"""
import glob, os, subprocess, sys, time
from pyannote.core import Annotation, Segment, Timeline
from pyannote.metrics.diarization import DiarizationErrorRate
import soundfile as sf

BENCH = os.environ.get("BENCH", os.path.expanduser("~/.cache/lake-speakers-bench"))
LAKE = os.environ.get("LAKE_BIN", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../target/release/lake"))
LIB = os.path.join(BENCH, "library")
EXTRA = os.environ.get("LAKE_SPEAKERS_ARGS", "").split()
args = [a for a in sys.argv[1:] if not a.startswith("--")]
per_file = "--files" in sys.argv
prefixes = args or ["ami", "vox"]


def rttm(text, uri):
    a = Annotation(uri=uri)
    for line in text.splitlines():
        p = line.split()
        if len(p) >= 8 and p[0] == "SPEAKER":
            a[Segment(float(p[3]), float(p[3]) + float(p[4])), len(a)] = p[7]
    return a


total = DiarizationErrorRate(collar=0.0, skip_overlap=False)
audio_s = wall_s = 0.0
for prefix in prefixes:
    m = DiarizationErrorRate(collar=0.0, skip_overlap=False)
    wrong_count = files = 0
    for wav in sorted(glob.glob(os.path.join(BENCH, "set", prefix + "*.wav"))):
        name = os.path.basename(wav)[:-4]
        dur = sf.info(wav).duration
        t0 = time.time()
        out = subprocess.run([LAKE, "--library", LIB, "speakers", wav, "--rttm", *EXTRA], check=True, capture_output=True, text=True).stdout
        wall_s += time.time() - t0
        audio_s += dur
        ref = rttm(open(wav[:-4] + ".rttm").read(), name)
        hyp = rttm(out, name)
        uem = Timeline([Segment(0, dur)])
        d = m(ref, hyp, uem=uem, detailed=True)
        total(ref, hyp, uem=uem)
        files += 1
        # people who talk for 2 s or more, against the voices Lake found
        real = sum(1 for l in ref.labels() if ref.label_duration(l) >= 2.0)
        wrong_count += real != len(hyp.labels())
        if per_file:
            print(f"  {name:18s} DER {100 * d['diarization error rate']:5.1f} %  people {real} found {len(hyp.labels())}")
    if files:
        c = m[:]
        t = c["total"]
        print(f"{prefix:8s} {files:3d} files  DER {100 * abs(m):5.2f} %  miss {100 * c['missed detection'] / t:.2f}  false alarm {100 * c['false alarm'] / t:.2f}  confusion {100 * c['confusion'] / t:.2f}  wrong number of people in {wrong_count}")
if len(prefixes) > 1:
    print(f"all      DER {100 * abs(total):5.2f} %")
print(f"{audio_s / 60:.1f} min of audio in {wall_s:.0f} s ({audio_s / max(wall_s, 1e-9):.0f}x real time)")
