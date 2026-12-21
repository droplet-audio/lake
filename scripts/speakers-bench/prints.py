"""How alike two voice prints are, by the seconds of speech each is made from.

  prints.py          (pip install sherpa-onnx pyarrow soundfile numpy)

From every AMI test meeting, for every person: stretches of 1.5, 3, 6, 12 and
24 s of their speech alone (reference turns, no overlap), each made into a
print with the model Lake uses. Prints the cosine between prints of the same
person (other stretches, a minute or more apart, or other meetings) and of
different people of one meeting, per pair of lengths, with the threshold at
which the two kinds of error are equal. This is where
`speakers::PRINT_HALF_S` and `MATCH_SHARE` come from: the same-person median
follows sqrt(a / (a + 3.3) * b / (b + 3.3)) and the equal-error threshold is
about 0.55 of it.
"""
import glob, io, os, random
import numpy as np, pyarrow.parquet as pq, sherpa_onnx, soundfile as sf

BENCH = os.environ.get("BENCH", os.path.expanduser("~/.cache/lake-speakers-bench"))
MODEL = os.path.join(BENCH, "library/models/wespeaker-resnet34-lm/wespeaker_en_voxceleb_resnet34_LM.onnx")
R, LENGTHS = 16000, [1.5, 3, 6, 12, 24]
random.seed(1)
extractor = sherpa_onnx.SpeakerEmbeddingExtractor(sherpa_onnx.SpeakerEmbeddingExtractorConfig(model=MODEL, num_threads=4))


def embed(x):
    s = extractor.create_stream()
    s.accept_waveform(R, x)
    s.input_finished()
    e = np.array(extractor.compute(s), np.float32)
    return e / np.linalg.norm(e)


rows = []  # meeting, person, seconds, where, print
meeting = 0
for path in sorted(glob.glob(os.path.join(BENCH, "data", "ami-test-*.parquet"))):
    f = pq.ParquetFile(path)
    for g in range(f.num_row_groups):
        for row in f.read_row_group(g).to_pylist():
            x, _ = sf.read(io.BytesIO(row["audio"]["bytes"]), dtype="float32")
            if x.ndim > 1:
                x = x.mean(1)
            people = sorted(set(row["speakers"]))
            grid = np.zeros((len(people), len(x) // 160 + 1), bool)  # 10 ms cells
            for a, b, who in zip(row["timestamps_start"], row["timestamps_end"], row["speakers"]):
                grid[people.index(who), int(a * 100):int(b * 100)] = True
            for p, who in enumerate(people):
                alone = np.flatnonzero(grid[p] & (grid.sum(0) == 1))
                for seconds in LENGTHS:
                    need = int(seconds * 100)
                    if len(alone) < need * 2:
                        continue
                    for _ in range(4):
                        a = random.randrange(0, len(alone) - need)
                        cells = alone[a:a + need]
                        if cells[-1] - cells[0] > need * 4:  # too scattered to be one stretch
                            continue
                        rows.append((meeting, who, seconds, cells[0] / 100, embed(np.concatenate([x[c * 160:c * 160 + 160] for c in cells]))))
            meeting += 1

cos = np.array([r[4] for r in rows]) @ np.array([r[4] for r in rows]).T
pairs = {}
for i, a in enumerate(rows):
    for j in range(i + 1, len(rows)):
        b = rows[j]
        same = a[1] == b[1]
        if same and a[0] == b[0] and abs(a[3] - b[3]) < 60:
            continue
        if not same and a[0] != b[0]:
            continue
        pairs.setdefault((min(a[2], b[2]), max(a[2], b[2]), same), []).append(cos[i, j])
print("seconds  seconds  same person: 5 % / median / 95 %   different: median / 95 %   equal-error threshold   0.55 x expected")
for a in LENGTHS:
    for b in LENGTHS:
        if b < a or (a, b, True) not in pairs or (a, b, False) not in pairs:
            continue
        s, d = np.array(pairs[(a, b, True)]), np.array(pairs[(a, b, False)])
        eer = min(np.arange(0.05, 0.8, 0.01), key=lambda t: abs((s < t).mean() - (d >= t).mean()))
        expected = np.sqrt(a / (a + 3.3) * b / (b + 3.3))
        print(f"{a:7} {b:8}   {np.percentile(s, 5):.2f} / {np.median(s):.2f} / {np.percentile(s, 95):.2f}            {np.median(d):.2f} / {np.percentile(d, 95):.2f}           {eer:.2f} ({100 * (s < eer).mean():.0f} % wrong)        {0.55 * expected:.2f}")
