# The label router

Lake gives every memory each of six labels that fits. A memory can have several, or none.

| Label | Means | Scope |
|---|---|---|
| conversation | You and other people talking, in person or on a call. | your own parts of the clip |
| reminder | Something you told yourself to do: a to-do, an appointment, a deadline. | one sentence is enough |
| idea | A thought, plan or idea you worked out aloud. | one sentence is enough |
| research | Something you want looked up or found out later. | one sentence is enough |
| list | Things to add to a list: shopping, books, films, gifts, packing. | one sentence is enough |
| media | TV, radio, a podcast or an announcement, not the people around you. | part by part |

They replace the eight single-choice categories and the bag-of-words classifier, which put
nearly everything under "Call". They are the first five routes of the ecosystem plan
(conversation, reminder to self, thought or idea, research request, list addition) plus media,
so that a TV in the room stops turning into people and action items.

## How it works

1. The transcript is read with a line break wherever nobody spoke for 5 seconds. Each line is
   cut into sentence spans (a full stop after "Dr" or "Mr" does not end one; unpunctuated ASR
   runs longer than 32 words become 20-word windows, 10 words apart) and into passages of about
   64 words that never cross a line break. Rules: `models/router/train.py` and
   `crates/lake-ml/src/router.rs`, kept identical by a test over 868 texts.
2. Each span is embedded once by **multilingual-e5-base** (Microsoft, MIT, 278 M parameters,
   about 100 languages, run with candle on the CPU, Accelerate on macOS). A passage is the mean
   of its spans' vectors plus seven numbers about how it is spoken (questions, short replies,
   "you", pace).
3. **Media is judged first, passage by passage.** A passage of 12 words or more that scores as
   media is set aside, and so is a whole line once two thirds of it is. The memory gets the
   media label when the most media-like fifth of its words scores over the threshold, so a
   film that plays for one minute of five counts and one odd passage in an evening does not.
   The parts set aside are stored with the memory as `media_parts` (times).
4. **Every other label reads only what is left**, the wearer's own passages: conversation is
   their mean, reminder, idea, research and list take the best span, which is shown as the
   reason under **Why**. A film's "I'll see you around" is therefore nobody's reminder.
   Passages under 12 words are neither conversation nor media: "Hello test test test" is
   just a short note.
5. Six logistic heads (`models/router/heads.json`, 44 KB, in the binary) turn vectors into
   scores; each label has its own threshold. The media threshold is picked for precision
   (F0.5): calling your own talk media hides it, which is worse than missing a film.
6. Corrections: clicking a label on a memory stores that memory's vector with the answer in
   `<library>/learned/router.json`. A later memory within cosine 0.88 of a correction is pulled
   towards it, harder the closer it is; everything else is untouched. A label set by hand always
   wins over Lake, and "Let Lake decide" hands it back.

Routing is a pipeline stage between `transcribe` and `enrich`. Without its model the stage
waits and the memory is otherwise finished; once the model arrives, older memories are sorted in
the background. A memory sorted by an older router (`provenance.router` is not this one's id,
`e5-router-v2`) is sorted again, and its title, summary, action items and people are then worked
out again, because they depend on which parts are media. A title typed by hand stays.

The title, the summary, the action items and the people come only from the parts that are not
media (`crates/lake-ml/src/enrich.rs`). Humming and counting-in ("Da ba da da") are not a
title; a clip with no words at all is titled "No speech". In the app the media parts of a
transcript are shown dimmed. Where you set media by hand, or an older router did, there are no
parts: the names go unless you also said conversation, the action items unless it is one.

## Data

- `models/router/data/train-segments.tsv`, `train-dialogues.txt`: about 420 short remarks and
  77 dialogues written for Lake.
- MASSIVE 1.1 (Amazon, CC BY 4.0), English training split: shopping-list, factoid and definition
  questions as positives, other assistant commands as negatives; at most 300 per intent.
- `models/router/external.py`: real talk and real film dialogue, up to 800 windows per corpus.
  Conversations: AMI Meeting Corpus (CC BY 4.0, via QMSum), Taskmaster-1 spoken dialogues
  (CC BY 4.0), CHiME-6 dinner parties at home (CC BY 4.0). Media: the Cornell Movie-Dialogs
  Corpus, as many windows as there are conversations. The films' text belongs to their owners
  and the corpus is distributed for research; none of it is in this repository or in the
  model's download. It is fetched at training time and what remains of it is six rows of
  numbers in `heads.json`. If that is not acceptable for a release, train without it and
  expect film recall to fall to where it was (below).
- The passage heads learn conversation and media from those windows; 600 of their sentences
  also serve as examples of what is not a reminder, an idea, a research request or a list.
  Real rows are weighted to half of the passage heads' training and a quarter of the span
  heads', classes balanced, and cross-validation folds never split a meeting, dialogue,
  evening or film.
- Thresholds are picked on out-of-fold scores, never on the evaluation sets. Every split of
  the real corpora is by meeting, dialogue, evening or film.

## Results

All numbers from the command under Retraining. "Before" is the first router
(`e5-router-v1`, lake PR 8), retrained from its own recipe (which reproduced its heads byte
for byte) and scored on the same held-out windows.

Real speech, never trained on:

| Set | Clips | Before | Now |
|---|---|---|---|
| Film dialogue (Cornell, 123 held-out films): called media | 150 | 52% | 99% |
| Film dialogue: also called a conversation | 150 | 97% | 3% |
| Film dialogue: a research request heard in it | 150 | 35% | 0.7% |
| Friends at dinner (CHiME-6, 2 held-out evenings): called a conversation | 150 | n/a | 94% |
| Friends at dinner: wrongly called media | 150 | n/a | 8% |
| AMI meetings, test meetings: exactly right | 60 | 100% (conversation only) | 98.3% |
| Taskmaster phone dialogues, held out: exactly right | 150 | 94.7% | 96.0% |
| Talk then a film, or a film then talk, in one clip: both found | 60 | n/a | 88.3% |

Lake's own written clips:

| Set | Clips | Micro F1 before | Micro F1 now | Exactly right now |
|---|---|---|---|---|
| Held-out clips, English (`eval-clips.txt`) | 152 | 0.897 | 0.865 | 76.3% |
| Held-out clips, Hungarian and German | 8 | 0.933 | 0.875 | 75.0% |
| Independent clips (`eval-independent.txt`) | 8 | 0.714 | 0.714 | 50% |

The written set got worse and that is the honest price: its conversations and its media were
written by the people who wrote the training data, and a router that has seen real films finds
some of those written dialogues scripted (4 of its 128 clips that are not media are now
called media: two long family dialogues, a catch-up and a read-out fact).
On real talk the same router is far better, and real talk is what a Droplet records.

Per label on the 152 English clips:

| Label | Precision | Recall | F1 |
|---|---|---|---|
| conversation | 0.83 | 0.81 | 0.82 |
| reminder | 0.93 | 0.84 | 0.89 |
| idea | 1.00 | 1.00 | 1.00 |
| research | 1.00 | 0.78 | 0.88 |
| list | 0.88 | 0.81 | 0.85 |
| media | 0.82 | 0.75 | 0.78 |

Single assistant-style commands (MASSIVE test, which is a different task: one short command,
no context) give F1 reminder 0.81, research 0.67, list 0.45 in English; German 0.60 / 0.70 /
0.63; Hungarian 0.77 / 0.62 / 0.72. Most list false positives there are "what is on my list"
and "remove X from my list", which MASSIVE does not count as adding to a list.

Speed, measured with the shipped candle build on a 4-core Linux container: 50 to 250 ms for
clips under a minute, about 2 s for a five-minute clip (every sentence is embedded once), plus
1.5 to 2 s to load the model once. The model is a 573 MB download (its weights in 16 bits, which loses nothing:
every value of the original 32-bit file is an exact 16-bit number), verified by SHA-256.

Measured and rejected: a trimmed vocabulary (the word list for 100 languages is 70% of the
model; keeping the 60,000 or 30,000 most common of 250,000 tokens gave English micro F1 0.835
and 0.799), multilingual-e5-small with the final recipe (235 MB, 0.823), five smaller embedders (multilingual-e5-small 0.855 dev F1,
bge-small 0.847, granite-107m 0.791, MiniLM 0.775, multilingual MiniLM 0.758, against 0.92 for
e5-base) and a local LLM (Qwen3-1.7B, 4-bit, zero-shot): micro F1 0.44 at about 4 s per clip.

## Known limits

- Someone talking to themselves at length ("this thing is so cool, let's see if it works")
  reads as a conversation. Text cannot tell one voice from two. Speaker labels
  (`docs/SPEAKERS.md`) are not used for sorting yet: on the first real Droplet clips they heard
  two voices in 38 seconds of one person and one voice in a film scene with several actors.
- About 1 in 12 stretches of real dinner-table talk is called media, and then its reminders
  are not read. The label is one click to turn off, and the correction is remembered.
- You talking over a TV in the same breath (no 5-second pause) is judged passage by passage
  from words alone. Telling the wearer's voice from a loudspeaker needs audio (wearer
  detection); on the bench recordings so far the two-mic delay did not separate them.
- Podcasts, the news and adverts are learned only from written examples, not from a corpus.
- Reminders said in passing inside a conversation ("I will write the role this week") are often
  missed; explicit ones ("remind me", "note to self") are found.
- No labelled Droplet recordings exist yet. `lake dataset FILE` writes every memory with its
  text, its labels and which of them were set by hand, so a few weeks of wearing one becomes
  the next evaluation set, and later training data.

## Your own clips as a test set

Everything needed is already kept, on this computer only: each clip's audio and transcript,
Lake's scores (`routing` in `memory.json`), every label you turned on or off
(`label_overrides`, also when you agreed with Lake), the log of corrections in the index, and
the vectors of corrected memories in `learned/router.json`.

```sh
lake dataset ~/droplet-labels.jsonl            # every transcribed memory
lake dataset ~/droplet-labels.jsonl --checked  # only those with a label set by hand
```

One JSON object per line: `id`, `when`, `duration_ms`, `droplet`, `text` (as the router reads
it, with line breaks at pauses), `labels`, `set_by_hand`, `lake` (the router's own scores),
`media_parts`, `title`, `title_by_hand`, and the paths of the audio and the transcript. The
file holds what was said: it is written where you ask and is sent nowhere.

## Retraining

```sh
pip install onnxruntime "tokenizers<1" scikit-learn numpy pandas pyarrow
python3 models/router/external.py fetch ~/router-data
# DIR: config.json, tokenizer.json and onnx/model.onnx of intfloat/multilingual-e5-base
# (revision d128750597153bb5987e10b1c3493a34e5a4502a), model.onnx moved next to the others
python3 models/router/train.py --embedder DIR \
  --prefix "query: " --massive MASSIVE_1.1_DIR --external ~/router-data --external-train 800 \
  --cache ~/router-data/vectors.pkl --out models/router/heads.json --fixtures
LAKE_ROUTER_MODEL=<library>/models/multilingual-e5-base cargo test -p lake-ml router
```

Training is deterministic (same heads byte for byte on every run). The last command checks that
Rust cuts 868 texts into the same spans and passages as Python, sets aside the same media
words, and scores the 160 held-out clips the same (largest difference 3.6e-6).
