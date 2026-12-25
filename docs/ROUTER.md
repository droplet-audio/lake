# The label router

Lake gives every memory at least one of three labels.

| Label | Means | Scope |
|---|---|---|
| memory | Something you said or heard that is none of the others: a thought, a note, a moment. | what is left |
| conversation | You and other people talking, in person or on a call. | your own parts of the clip |
| reminder | Something you told yourself to do: a to-do, an appointment, a deadline, something to add to a list. | one sentence is enough |

Conversation and reminder are found by the router and can come together (a chat
that ends with "remind me to bring wine" is a conversation and a reminder). **Memory is what a
clip is when it is neither**, so no memory is left without a label: a thought said
aloud, "testing, testing", humming, a clip with no words, a film playing in the room.

Until Lake 0.1.1 there were six labels (conversation, reminder, idea, research, list, media)
and a memory could have none. On the first real Droplet library that left 9 of 12 clips
unlabelled: they were short things said alone, and no label meant that. An idea is
now a memory and something to add to a list is a reminder. Media is no longer a label, but TV and film are still found and set aside
(below), so a film's script is not read as your conversation or your reminder.

Until Lake 0.4.1 Research ("something you want looked up or found out later") was a fourth
label. It was taken out to keep the set small: such a memory is now a Memory, or whatever else
it is. No head was trained again for that. Each label has a head of its own, fitted and given
its threshold apart from the others, so the research head was removed from `heads.json` and the
other four are the same numbers as before; the router is still `e5-router-v3` and nothing is
sorted again. A library from before opens as it is: a memory Lake called Research loses that
label the next time the app starts (or with `lake route --all`), and one you set to Research
by hand keeps it in `memory.json`, where it shows again if you make a label of that name
(`lake labels add Research`).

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
3. **Media is judged first, passage by passage**, by a head of its own. A passage of 12 words
   or more that scores as media is set aside, and so is a whole line once two thirds of it is.
   That happens only when the most media-like fifth of the clip's words scores over the
   threshold, so a film that plays for one minute of five counts and one odd passage in an
   evening does not. The parts set aside are stored with the memory as `media_parts` (times)
   and shown dimmed in the transcript.
4. **The labels read only what is left**, the wearer's own passages: conversation is their
   mean, reminder takes its best span, which is shown as the reason under **Why**.
   A film's "I'll see you around" is therefore nobody's reminder. Passages under 12 words are
   not a conversation: "Hello test test test" is a memory.
5. Four logistic heads (`models/router/heads.json`, 30 KB, in the binary) turn vectors into
   scores: conversation, reminder, media and list, each with its own threshold.
   List is not a label either: "we're out of milk, put it on the shopping list" is a
   reminder. A sentence's reminder score is the higher of the reminder head and the list
   head, the list head's score first put on the reminder head's scale, so the reminder
   threshold decides for both. (One head trained on both kinds was worse at each: plain
   reminders such as "tomorrow I have to ring the insurance company" fell under the
   threshold.) The media
   threshold is picked for precision (F0.5): setting your own talk aside hides it, which is
   worse than missing a film.
6. **Memory** has no head. Its score is one minus the higher of the other two, and it is on
   when neither is. The rule is applied again after your own changes
   (`Memory::settle_labels`): turn Conversation off on a clip and it becomes a Memory, turn
   Conversation on on a Memory and it is a Conversation. Memory can also be set by hand beside
   another label, or turned off.
7. Corrections: clicking Conversation or Reminder on a memory stores that memory's
   vector with the answer in `<library>/learned/router.json`. A later memory within cosine
   0.88 of a correction is pulled towards it, harder the closer it is; everything else is
   untouched. A label set by hand always wins over Lake, and "Let Lake decide" hands it back.

Routing is a pipeline stage between `transcribe` and `enrich`. Without its model the stage
waits and the memory is otherwise finished; once the model arrives, older memories are sorted in
the background. A memory sorted by an older router (`provenance.router` is not this one's id,
`e5-router-v3`) is sorted again, and its title, summary, action items and people are then worked
out again, because they depend on which parts are media. A title typed by hand stays, and so
does every label set by hand that still exists.

The title, the summary, the action items and the people come only from the parts that are not
media (`crates/lake-ml/src/enrich.rs`). Humming and counting-in ("Da ba da da") are not a
title; a clip with no words at all is titled "No speech" and is a memory.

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
  model's download. It is fetched at training time and what remains of it is rows of
  numbers in `heads.json`. If that is not acceptable for a release, train without it and
  expect film recall to fall to where it was (below).
- The data files still carry the six old labels. `train.py` reads idea and research as a
  plain memory and list as a reminder (`today`). A row that is only a list item trains the list head and is
  left out of the reminder head's training.
- The passage heads learn conversation and media from those windows; 600 of their sentences
  also serve as examples of what is not a reminder.
  Real rows are weighted to half of the passage heads' training and a quarter of the span
  heads', classes balanced, and cross-validation folds never split a meeting, dialogue,
  evening or film.
- Thresholds are picked on out-of-fold scores, never on the evaluation sets. Every split of
  the real corpora is by meeting, dialogue, evening or film.

## Results

All numbers from the commands under Retraining, router `e5-router-v3`. "Exactly right" means
the clip got its labels and no other; media is not a label and is reported apart.

They were measured while Research was a fourth label and have not been measured again since
it was taken out. The conversation, reminder, media and list heads are the same, so the rows
about them hold. "Exactly right", micro F1 and the memory row counted research too: a clip
that was a research request now counts as a memory, which moves those figures a little.

### Bag of words against the embedder

Before choosing, the same heads were trained twice on the same rows: on a bag of words
(TF-IDF over words and word pairs, 8,192 features, `--features bow`) and on the embedder's
vectors. Same spans, same passages, same media rule, thresholds picked the same way.

| Set | Clips | Bag of words | Embedder (shipped) |
|---|---|---|---|
| The first real Droplet library (12 clips, 11 with words): exactly right | 11 | 10 | 11 |
| Lake's written clips, English (`eval-clips.txt`): exactly right | 152 | 65.8% | 80.3% |
| Lake's written clips, English: micro F1 | 152 | 0.752 | 0.849 |
| Lake's written clips, Hungarian and German: exactly right | 8 | 1 | 6 |
| Independent clips (`eval-independent.txt`): exactly right | 8 | 4 | 5 |
| AMI meetings, test meetings: a conversation | 60 | 100% | 100% |
| Taskmaster phone dialogues, held out: a conversation | 150 | 99.3% | 98.0% |
| Friends at dinner (CHiME-6, 2 held-out evenings): a conversation | 150 | 96.7% | 94.0% |
| Film dialogue (Cornell, 123 held-out films): a memory, nothing else | 150 | 96.7% | 96.7% |
| Talk then a film, or a film then talk: a conversation | 60 | 90.0% | 90.0% |
| Single spoken commands, English (MASSIVE test): reminder F1 | 2,292 | 0.62 | 0.66 |
| Single spoken commands, German: reminder F1 | 2,292 | 0.03 | 0.60 |
| Single spoken commands, Hungarian: reminder F1 | 2,292 | 0.14 | 0.75 |

Reading it: telling a conversation from a film or from one person is mostly a matter of
which words are there, and a bag of words does that as well as the embedder, a little better
on dinner-table talk (those windows come from corpora it also trained on, though from other
meetings, evenings and films). A reminder depends on what a sentence means, and
there the embedder is ahead everywhere: 80% against 66% of the written clips exactly right.
The bag of words knows no word of any language
it was not trained in. The embedder is what ships. The bag of words stays in `train.py` as
the baseline to beat.

The real Droplet clips are all things said alone, or a film: every one is a memory, and
two of them hold a film that is set aside.
Their text is not in this repository.

### The shipped router, per label

Lake's written clips, English, 152:

| Label | Precision | Recall | F1 |
|---|---|---|---|
| memory | 0.75 | 0.90 | 0.82 |
| conversation | 0.83 | 0.81 | 0.82 |
| reminder | 0.91 | 0.87 | 0.89 |

Most of what is wrongly called a memory is a missed label: a conversation set aside as
media, or a reminder said too much in passing. Media parts on the same
set: precision 0.82, recall 0.75 (24 clips hold media). On the real corpora media is found
in 149 of 150 film windows, and wrongly in 12 of 150 dinner windows, 6 of 150 phone
dialogues and 1 of 60 meetings.

The written set is harder than real talk and that is the honest price of training on real
corpora: its conversations and its media were written by the people who wrote the training
data, and a router that has seen real films finds some of those written dialogues scripted.

Speed, measured with the shipped candle build on a 4-core Linux container: 50 to 250 ms for
clips under a minute, about 2 s for a five-minute clip (every sentence is embedded once), plus
1.5 to 2 s to load the model once. The model is a 392 MB download, verified by SHA-256.
Its word table (192 of its 278 million weights) is stored at 8 bits a weight and every other
matrix as 16-bit floats, which lose nothing: every value of the original 32-bit file is an
exact 16-bit number. Lake expands the file to 32-bit floats when it loads the model, so the
model runs as it does from floats. Against the float weights, on the 160 held-out clips no
label and no media part changes and the largest score difference is 0.004. On the recall
benchmark's 8,498 searches (docs/RECALL.md), run by Lake with each file, the first result is
the same for 8,414, 8 searches come out better and 10 worse, and the stored vectors differ in
0.4% of their bytes, each by one step: results that were nearly tied sometimes swap places.
A library that has the 573 MB float file Lake 0.4 downloaded keeps using it.

Smaller files were measured and rejected. With the encoder's own matrices at 8 bits as well
(312 MB) every vector moves the same way: the media score rises on 151 of 167 passages and
falls on none, by 0.03 to 0.05 near the threshold, so 3 of the 160 clips become media and one
of them loses its reminder. With only the attention matrices left as floats (339 MB) the
media score holds, but the conversation score drifts up by 0.002 on average and 3 of 83
benchmark video clips that sat just under the threshold became conversations. Either file
would need heads trained on its own vectors.

A bag of words would need no download and a few milliseconds; that was weighed and the
labels were judged worth it.

Measured and rejected for the six-label router (lake PR 8 and 13), not repeated here: a
trimmed vocabulary, multilingual-e5-small, five smaller embedders and a local LLM
(Qwen3-1.7B, 4-bit, zero-shot: micro F1 0.44 at about 4 s per clip).

## Known limits

- Someone talking to themselves at length can read as a conversation. Text cannot tell one voice from two. Speaker labels
  (`docs/SPEAKERS.md`) are not used for sorting yet: on the first real Droplet clips they heard
  two voices in 38 seconds of one person and one voice in a film scene with several actors.
- About 1 in 12 stretches of real dinner-table talk is set aside as media. The memory is
  then called a memory, not a conversation, and its reminders are not read. Conversation can
  be turned on by hand; the dimming cannot be turned off yet (media used to be a label with
  a switch, and is not one any more).
- Counting list items as reminders costs precision on single English commands: on the
  MASSIVE test, reminder precision is 0.49 (0.66 before, with list items left unscored),
  recall 0.98. That test also holds "what is on my list" and "remove X from my list", which
  it counts as not a reminder. On whole clips reminder precision is 0.91.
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

`python3 models/router/train.py ... --dataset ~/droplet-labels.jsonl --errors` scores the
router (or, with `--features bow`, the baseline) against that file.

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

The last line holds the Rust scores to train.py's: within 0.002 from a folder with the float
weights train.py read, as `model.safetensors`, and within 0.01 from the folder Lake downloads
(`model.gguf`, word table at 8 bits). The float file is
`https://huggingface.co/mlx-community/multilingual-e5-base-mlx/resolve/576fdf3eab52a419f6d126a0c4d7c59b3882ffde/weights.00.safetensors`
(SHA-256 `458f963b0526da91fde95c0e61a3097a9a84e02a8d2f8114a53ff26bbc40d5dd`, intfloat's weights
as 16-bit floats), and Lake's file is written from it:

```sh
cargo run --release -p lake-ml --no-default-features --example pack_embedder -- \
    model.safetensors model.gguf
```

The bag-of-words baseline is the same command with `--features bow` and without `--out` and
`--fixtures` (it writes nothing).

Training is deterministic (same heads byte for byte on every run). The last command checks that
Rust cuts 868 texts into the same spans and passages as Python, sets aside the same media
words, and scores the 160 held-out clips the same (largest difference 3.6e-6).
