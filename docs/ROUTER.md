# The label router

Lake gives every memory each of six labels that fits. A memory can have several, or none.

| Label | Means | Scope |
|---|---|---|
| conversation | You and other people talking, in person or on a call. | the whole clip |
| reminder | Something you told yourself to do: a to-do, an appointment, a deadline. | one sentence is enough |
| idea | A thought, plan or idea you worked out aloud. | one sentence is enough |
| research | Something you want looked up or found out later. | one sentence is enough |
| list | Things to add to a list: shopping, books, films, gifts, packing. | one sentence is enough |
| media | TV, radio, a podcast or an announcement, not the people around you. | the whole clip |

They replace the eight single-choice categories and the bag-of-words classifier, which put
nearly everything under "Call". They are the first five routes of the ecosystem plan
(conversation, reminder to self, thought or idea, research request, list addition) plus media,
so that a TV in the room stops turning into people and action items.

## How it works

1. The transcript is cut into sentence spans (unpunctuated ASR runs longer than 32 words into
   20-word windows, 10 words apart) and into passages of about 64 words. Rules: `models/router/train.py` and
   `crates/lake-ml/src/router.rs`, kept identical by a test over 848 texts.
2. Each span is embedded once by **multilingual-e5-base** (Microsoft, MIT, 278 M parameters,
   about 100 languages, run with candle on the CPU, Accelerate on macOS).
3. Span labels (reminder, idea, research, list) take the best span's score, and that span is
   shown as the reason under **Why**, with a jump to where it is said. Passage labels
   (conversation, media) average the passages, each passage being the mean of its spans'
   vectors plus seven numbers about how it is spoken (questions, short replies, "you", pace).
4. Six logistic heads (`models/router/heads.json`, 44 KB, in the binary) turn vectors into
   scores; each label has its own threshold.
5. Corrections: clicking a label on a memory stores that memory's vector with the answer in
   `<library>/learned/router.json`. A later memory within cosine 0.88 of a correction is pulled
   towards it, harder the closer it is; everything else is untouched. A label set by hand always
   wins over Lake, and "Let Lake decide" hands it back.

Routing is a pipeline stage between `transcribe` and `enrich`. Without its model the stage
waits and the memory is otherwise finished; once the model arrives, older memories are sorted in
the background. With media on, names in the transcript are dropped (they are the programme's)
unless you said by hand that it was a conversation, and a clip that is media alone keeps no
action items.

## Data

- `models/router/data/train-segments.tsv`, `train-dialogues.txt`: about 400 short remarks and
  77 dialogues written for Lake.
- MASSIVE 1.1 (Amazon, CC BY 4.0), English training split: shopping-list, factoid and definition
  questions as positives, other assistant commands as negatives; at most 300 per intent.
- `models/router/external.py`: 40 windows each from the AMI Meeting Corpus (CC BY 4.0, via
  QMSum) and Taskmaster-1 spoken dialogues (CC BY 4.0), for the conversation head only.
  Without them the router found 72% of real meetings; with them, all 60 held-out windows.
- Thresholds are picked on out-of-fold scores of Lake's own rows, never on the evaluation sets.

## Results

All numbers from `python3 models/router/train.py … --external DIR --external-train 40`.

| Set | Clips | Micro F1 | Exactly right |
|---|---|---|---|
| Held-out clips, English (`eval-clips.txt`, never trained on) | 152 | 0.897 | 77.6% |
| Held-out clips, Hungarian and German | 8 | 0.933 | 87.5% |
| AMI meetings, test meetings (conversation only) | 60 | 1.000 | 100% |
| Taskmaster phone dialogues, held out (conversation, media) | 150 | 0.974 | 94.7% |
| Independent clips (`eval-independent.txt`, written before the router) | 8 | 0.714 | 50% |

Per label on the 152 English clips:

| Label | Precision | Recall | F1 |
|---|---|---|---|
| conversation | 0.83 | 0.93 | 0.88 |
| reminder | 0.93 | 0.84 | 0.89 |
| idea | 1.00 | 1.00 | 1.00 |
| research | 0.92 | 0.89 | 0.91 |
| list | 0.82 | 1.00 | 0.90 |
| media | 0.86 | 0.79 | 0.83 |

Single assistant-style commands (MASSIVE test, which is a different task: one short command,
no context) give F1 reminder 0.83, research 0.70, list 0.42 in English; German 0.59 / 0.70 /
0.58; Hungarian 0.77 / 0.66 / 0.69. Most list false positives there are "what is on my list"
and "remove X from my list", which MASSIVE does not count as adding to a list.

Speed: 43 ms median, 99 ms p95 per clip with onnxruntime on 4 cores; the shipped candle build
takes about 100 to 130 ms per clip on the same 4-core Linux container, plus 1.5 to 2 s to load
the model once. The model is a 573 MB download (its weights in 16 bits, which loses nothing:
every value of the original 32-bit file is an exact 16-bit number), verified by SHA-256.

Measured and rejected: a trimmed vocabulary (the word list for 100 languages is 70% of the
model; keeping the 60,000 or 30,000 most common of 250,000 tokens gave English micro F1 0.835
and 0.799), multilingual-e5-small with the final recipe (235 MB, 0.823), five smaller embedders (multilingual-e5-small 0.855 dev F1,
bge-small 0.847, granite-107m 0.791, MiniLM 0.775, multilingual MiniLM 0.758, against 0.92 for
e5-base) and a local LLM (Qwen3-1.7B, 4-bit, zero-shot): micro F1 0.44 at about 4 s per clip.

## Known limits

- From text alone, TV drama, podcasts and game shows read like conversation: those clips get
  conversation and media both. Telling the wearer's voice from a loudspeaker needs audio
  (wearer detection, diarization); until then names are dropped whenever media is on.
- Reminders said in passing inside a conversation ("I will write the role this week") are often
  missed; explicit ones ("remind me", "note to self") are found.
- The English clip set was written by the same people who wrote the training data. The
  independent set and the two real corpora are there to catch that; the independent set has
  only 8 clips, and two of its four conversations (long work talk without questions) are missed.
- No real Droplet recordings are labelled yet. The first labelled Stage 0 recordings should
  become the next evaluation set.

## Retraining

```sh
pip install onnxruntime "tokenizers<1" scikit-learn numpy pandas pyarrow
python3 models/router/external.py fetch ~/router-data
# DIR: config.json, tokenizer.json and onnx/model.onnx of intfloat/multilingual-e5-base
# (revision d128750597153bb5987e10b1c3493a34e5a4502a), model.onnx moved next to the others
python3 models/router/train.py --embedder DIR \
  --prefix "query: " --massive MASSIVE_1.1_DIR --external ~/router-data --external-train 40 \
  --out models/router/heads.json --fixtures
LAKE_ROUTER_MODEL=<library>/models/multilingual-e5-base cargo test -p lake-ml router
```

Training is deterministic (same heads byte for byte on every run). The last command checks that
Rust scores the 160 held-out clips the same as Python (largest difference 1.6e-6).
