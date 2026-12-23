# Recall: measuring whether Lake finds things again

Lake is a memory, so the question that matters is whether a person gets back to a moment they
recorded, and to the detail that was said in it: the price, the date, the name. This is
measured by `scripts/recall-bench/` on real recordings, through the same two commands a person
has: `lake import` and `lake search`. Nothing in it reads Lake's files or links its code, so
any build can be measured against any other, and a change to search comes with its numbers.

```sh
scripts/recall-bench/bench.sh                                   # all three sets, the lake in target/release
scripts/recall-bench/bench.sh videos                            # one set: the smallest
LAKE_BIN=/path/to/lake LABEL=mine scripts/recall-bench/bench.sh # another build, same library
```

The first run downloads 12 GB of recordings into `~/.cache/lake-recall-bench` (`$BENCH`), has
Lake download its own models there (1.1 GB) and sends 35 hours of audio through `lake import`:
about three hours on four cores, more than half of it for the meetings. After that a run of
0.2.1 takes under a minute, because the library is kept: the Lake being measured makes its own
index over it (`lake reindex`) and only the searches run again. Everything the benchmark needs
lives in `$BENCH`, also the two Python packages that cut the clips when your Python does not
have them, so deleting that folder removes all of it.

## What is searched for

Every search is made from the **human** transcript of a recording, never from what Lake's
recogniser wrote. That is the point: a person remembers what was said, not how it was spelled
in the transcript.

**A detail.** A question whose answer was said in the clip and is not in the question: a
number, a price, a date, a name, a place. Each one is written by hand in two ways, as a person
would ask it ("how much a day would they pay for running the boat") and as the words remembered
from around it ("run boat pay per day"). 527 details, 1,054 searches. Both use some of the
words that were said and some of the asker's own: of a question's distinctive words about
seven in ten were said within 20 s of the answer, of the keywords' about nine in ten, in each
of the three sets.

**A clip**, in five ways:

| What is typed | Where it comes from |
|---|---|
| Two words you remember | by rule: the two rarest words of a 14 s stretch of talk |
| Three words you remember | by rule: its three rarest words |
| Three ordinary words | by rule: three words of middling rarity from it |
| Two words, one mistyped | by rule: the two rarest, with one slip of the finger in the longer one |
| A description of the moment | by hand: one line about what happens there, in other words than were said |

The rule picks two such stretches per clip (at least 20 words, three of them said in few other
clips) with a fixed seed, so the searches are the same on every run: 1,689 stretches, 6,756
rule-made searches, and 688 descriptions. A description stays further from the words that
were said than a detail does: of its distinctive words about three in ten were said around the
moment it describes in the conversations, four in ten in the meetings and half in the videos.

## What counts

For a detail, with the first three results in view:

- **clip in first 3**: the clip that holds the answer is one of them.
- **detail in first 3**: one of them is that clip, and playing it from the moment Lake shows
  reaches the answer within 30 seconds (the sentence with the answer starts no later than 30 s
  after the moment's start and ends no earlier than 3 s before it, or the moment covers it).
  This is the number that says a detail was recovered.
- **in the quote**: the moment shown overlaps the sentence with the answer, so the answer is on
  the screen without playing anything.
- **with other moments**: as "detail in first 3", also counting the other moments Lake lists
  under those results.

For a clip: **first** (it is the first result), **in first 5**, **nothing** (the search came
back empty) and **moment** (it is first, and the moment shown overlaps the 14 s stretch).

A result's moment is read from `start_ms` and `end_ms` of an entry of `lake search --json`
(ignored when `in_title` is set), other moments from its `more` list, the memory from `id`. A
Lake whose results carry no times, as 0.2.1's do not, shows "no times" in those columns.

## Lake 0.2.1

Measured on 22 December 2026 on a four-core Linux machine, with the models 0.2.1 installs. It
answers a search with clips and gives no times, so the columns that need a moment are empty for
it: 0.2.1 can bring back the clip, not the detail.

| A detail: what is typed | Set | Searches | Clip in first 3 |
|---|---|---|---|
| A question about the detail | conversations | 68 | 11.8% |
| A question about the detail | videos | 44 | 9.1% |
| A question about the detail | meetings | 415 | 12.3% |
| Words from around the detail | conversations | 68 | 57.4% |
| Words from around the detail | videos | 44 | 72.7% |
| Words from around the detail | meetings | 415 | 45.1% |

| A clip: what is typed | Set | Searches | First | In first 5 | Nothing |
|---|---|---|---|---|---|
| Two words you remember | conversations | 480 | 67.7% | 70.0% | 30.0% |
| Two words you remember | videos | 265 | 81.1% | 84.2% | 15.8% |
| Two words you remember | meetings | 944 | 60.4% | 62.1% | 36.1% |
| Three words you remember | conversations | 480 | 64.4% | 64.8% | 35.2% |
| Three words you remember | videos | 265 | 77.4% | 78.9% | 21.1% |
| Three words you remember | meetings | 944 | 52.1% | 52.5% | 47.0% |
| Three ordinary words | conversations | 480 | 68.5% | 70.4% | 29.6% |
| Three ordinary words | videos | 265 | 81.1% | 86.0% | 13.2% |
| Three ordinary words | meetings | 944 | 58.6% | 60.1% | 39.1% |
| Two words, one mistyped | conversations | 480 | 0.2% | 0.2% | 99.8% |
| Two words, one mistyped | videos | 265 | 0.8% | 0.8% | 99.2% |
| Two words, one mistyped | meetings | 944 | 0.2% | 0.2% | 99.8% |
| A description of the moment | conversations | 120 | 0.0% | 0.0% | 100.0% |
| A description of the moment | videos | 96 | 1.0% | 1.0% | 99.0% |
| A description of the moment | meetings | 472 | 0.2% | 0.2% | 99.8% |

0.2.1 lists a clip only when every typed word is in its transcript, or begins a word of it. So
a search comes back empty when the recogniser heard one of the words differently (three in ten
of the two-word searches on the conversations, more than a third on the meetings, where the
voices are far from the microphone), when a letter is mistyped, and nearly always when a
person asks or describes instead of quoting. A third remembered word makes it worse, not
better.

This is the baseline. A change to search adds its numbers below, measured the same way.

## Lake 0.3.0

Measured on 22 December 2026 on the same machine and the same libraries, as 0.2.1 imported
them, with main at f7b84c1, the commit 0.3.0 was cut from (the release commit after it changes
only the version). It is the search that finds moments inside memories (#65), also by near
spelling and by meaning (#73), and can be kept to a period of time (#74). Every result comes
with a moment, so every column is filled. The columns are with the meaning model, which is
what `lake search` and the app use, and the last one is `lake search --words-only`.

| A detail: what is typed | Set | Searches | Clip in first 3 | Detail in first 3 | In the quote | With other moments | Detail in first 3, words only |
|---|---|---|---|---|---|---|---|
| A question about the detail | conversations | 68 | 95.6% | 86.8% | 82.4% | 95.6% | 86.8% |
| A question about the detail | videos | 44 | 100.0% | 93.2% | 86.4% | 100.0% | 86.4% |
| A question about the detail | meetings | 415 | 94.5% | 88.7% | 76.4% | 93.7% | 82.2% |
| Words from around the detail | conversations | 68 | 97.1% | 94.1% | 83.8% | 97.1% | 91.2% |
| Words from around the detail | videos | 44 | 100.0% | 90.9% | 88.6% | 97.7% | 88.6% |
| Words from around the detail | meetings | 415 | 97.3% | 94.7% | 83.6% | 96.9% | 89.9% |

| A clip: what is typed | Set | Searches | First | In first 5 | Moment | In first 5, words only |
|---|---|---|---|---|---|---|
| Two words you remember | conversations | 480 | 84.2% | 94.4% | 81.0% | 92.7% |
| Two words you remember | videos | 265 | 91.7% | 99.2% | 82.6% | 98.5% |
| Two words you remember | meetings | 944 | 74.8% | 89.8% | 70.0% | 85.7% |
| Three words you remember | conversations | 480 | 94.8% | 98.1% | 91.7% | 97.3% |
| Three words you remember | videos | 265 | 97.4% | 99.2% | 90.2% | 99.6% |
| Three words you remember | meetings | 944 | 86.1% | 94.4% | 81.9% | 93.0% |
| Three ordinary words | conversations | 480 | 91.5% | 96.7% | 88.1% | 95.8% |
| Three ordinary words | videos | 265 | 92.5% | 99.6% | 85.3% | 99.2% |
| Three ordinary words | meetings | 944 | 83.6% | 93.6% | 79.7% | 91.9% |
| Two words, one mistyped | conversations | 480 | 81.0% | 91.2% | 77.3% | 90.6% |
| Two words, one mistyped | videos | 265 | 90.6% | 98.5% | 81.5% | 97.7% |
| Two words, one mistyped | meetings | 944 | 70.3% | 86.8% | 66.1% | 83.1% |
| A description of the moment | conversations | 120 | 67.5% | 89.2% | 54.2% | 64.2% |
| A description of the moment | videos | 96 | 94.8% | 99.0% | 87.5% | 99.0% |
| A description of the moment | meetings | 472 | 89.6% | 97.7% | 74.2% | 88.3% |

No search came back empty: this search lists what is nearest even when little fits. So the
benchmark, which only asks for things that were recorded, cannot say how Lake answers a search
for something that never was.

Where 0.2.1 lists the clip for one detail question in eight and has no moment to open, this
search opens within 30 seconds of the answer for 87% to 93% of them. A mistyped word, which
0.2.1 never survives, still finds the clip among the first five for 87% to 98%, and a
description for 89% to 99%. The meaning model carries the descriptions (the conversations go
from 64% to 89% with it) and adds up to 7 points to the detail questions. On the two-word
searches it adds 1 to 4 points: those are won by words.

It is weakest where a description has to land on the moment and not only on the clip (the
first result is the right moment for 54% of the conversations' descriptions and 74% of the
meetings'), and on the meetings' short searches, where the recogniser heard a quarter of the
distinctive words differently: the clip is first for 75% of the two-word searches there, and
for 70% when one word is mistyped.

A run with the meaning model takes about half a second a search here, because every
`lake search` loads the model: 80 minutes for the three sets on four cores. With
`--words-only` it takes under two.

This search was shaped with all the searches of the conversations and the videos in view,
before a part of them was held out (see the next section), so neither part of those two sets
is unseen by it. The meetings are unseen: they were added after its ranking last changed, and
nothing in it was tuned on them. For the record, the held-out part:

| Held-out part: what is typed | Set | Searches | 0.2.1 | 0.3.0, words only | 0.3.0, with the meaning model |
|---|---|---|---|---|---|
| A question about the detail: detail in first 3 | conversations | 27 | no moments (clip in first 3: 7.4%) | 92.6% | 88.9% |
| A question about the detail: detail in first 3 | videos | 25 | no moments (clip in first 3: 16.0%) | 84.0% | 92.0% |
| A question about the detail: detail in first 3 | meetings | 158 | no moments (clip in first 3: 13.9%) | 77.8% | 88.0% |
| Two words you remember: in first 5 | conversations | 200 | 70.0% | 92.5% | 93.0% |
| Two words you remember: in first 5 | videos | 122 | 79.5% | 97.5% | 99.2% |
| Two words you remember: in first 5 | meetings | 368 | 62.0% | 87.8% | 92.1% |
| Two words, one mistyped: in first 5 | conversations | 200 | 0.5% | 90.0% | 91.5% |
| Two words, one mistyped: in first 5 | videos | 122 | 0.8% | 95.9% | 96.7% |
| Two words, one mistyped: in first 5 | meetings | 368 | 0.5% | 83.7% | 88.0% |
| A description of the moment: in first 5 | conversations | 50 | 0.0% | 64.0% | 88.0% |
| A description of the moment: in first 5 | videos | 42 | 0.0% | 100.0% | 100.0% |
| A description of the moment: in first 5 | meetings | 184 | 0.0% | 87.0% | 98.4% |

## Tuning a search on it

A search whose weights or thresholds were chosen by looking at these numbers has fitted these
recordings, and its numbers on them flatter it. So two recordings in five are held out: 25 of
the 60 conversations, 22 of the 50 videos and 92 of the 236 meetings, with every search that
points into them (210 of the 527 details, 276 of the 688 descriptions, 690 of the 1,689
stretches).

```sh
PART=tune scripts/recall-bench/bench.sh        # while choosing: the other three in five
PART=held-out scripts/recall-bench/bench.sh    # once, when the choice is made
```

A recording's side comes from a hash of its name (`held_out` in `recall.py`; the name is the
clip's file name without a last `-<number>`), so it never changes, every clip of a recording
is on one side, and a set of your own is split the same way. Every clip stays in the library
for both runs: the searches of one part still have the other part's clips to be confused with.
A run of one part writes `results-<label>-<part>.json`, and every row of a results file says
which part its clip is in (`held_out`).

Compare two builds on the same part, never one part with the other, because the parts are not
equally hard: 0.2.1 has the clip in its first five for 88.1% of the two-word searches in the
videos to tune on and for 79.5% of those held out (70.0% and 70.0% in the conversations). And
the held-out part is small. In the conversations and the videos together, one of its 52
details is two points, and a number near 90% is known to about 8 points either way. The
meetings hold out 158 details and 184 descriptions, which narrows that to about 5 points. So
only a large difference between two builds means something there.

The tables above are the whole run. A change that was tuned on the benchmark says so, and adds
its numbers on the held-out part next to the baseline's.

## The recordings

| Set | What it is | Clips | Licence |
|---|---|---|---|
| `conversations` | The first 10 minutes of each of the 60 recordings of the Santa Barbara Corpus of Spoken American English: everyday talk recorded where it happened (kitchens, a bank, a classroom, a town meeting, a guided tour), with overlap, laughter and background noise. As packaged in `dklement/SBCSAE` on Hugging Face. | 240 | CC BY-ND 3.0 |
| `videos` | The first 7.5 minutes of 50 YouTube videos under a Creative Commons licence whose captions were typed by their uploaders (lectures, tutorials, interviews, vlogs), from YODAS2 (`espnet/yodas2.1`, subset `en000`). | 133 | CC BY 4.0 |
| `meetings` | The first 5 minutes of 236 meetings from the NOTSOFAR-1 Recorded Meeting Dataset (Microsoft, `microsoft/NOTSOFAR` on Hugging Face): three to eight people in a meeting room talk through a topic they were given, a different one in nearly every meeting (planning a festival, designing an aquarium, a job interview). One microphone in the room (the device `sc_meetup_0`), so the voices are far from it and often overlap. | 472 | CC BY 4.0 |

The licence named for the conversations is the corpus's own, UC Santa Barbara's. The Hugging
Face package that carries it is labelled MIT, which cannot widen that: the recordings are used
as published, only to measure against, and are not passed on.

Each recording is cut into clips of 150 s, and a clip with fewer than 60 transcribed words is
left out. The audio is written as published, so Lake does its own decoding, cleaning and
transcribing. The transcripts are used as they are, minus what cannot be heard as words (notes
such as laughter, the transcribers' marks, names replaced by pseudonyms, words cut off mid-way).

The 50 videos are the ones left of the 60 in the first two shards that pass a caption check
(150 s or longer, at least 300 words of captions covering 70% of the video or more, 90 to 230
words a minute, plain English text, no rolling repeats): six were dropped because their
captions are not a transcript of the audio (Lake's recogniser heard under 12% of their
distinctive words; the ones kept are all above 35%), four because the text is machine
narration. Their ids are in `sets/videos/videos.txt`.

The 236 meetings are the ones the dataset publishes with a human transcript (its training set,
first development set and evaluation set, in the versions of 25 August 2024), less one whose
transcript has one speaker's lines six seconds late; their ids are in
`sets/meetings/meetings.txt`. Only the transcript and that one microphone's file are
downloaded for each. The meetings are staged: 26 people in changing groups, six minutes a
topic. The talk is unscripted, but it is nobody's own day. The two clips of a meeting share
its topic, so a description can fit both, and it counts as a miss when the other clip comes
first. It is also the hardest of the three sets to hear: Lake's recogniser has 76% of a clip's
distinctive words in the median, against 85% in the conversations and 95% in the videos.

**Recordings and transcripts are never committed.** They are downloaded into `$BENCH` and stay
there. The repository holds only `sets/<set>/described.json` and `details.json`: the
hand-written searches, each with the recording and time it points at, and for a detail which
words of that transcript line are the answer. `prepare.py` refuses a question that contains its
own answer, and a phrase that repeats five words in a row of a transcript.

## Your own recordings

`recall.py` takes any folder that looks like a set:

```
myset/
  clips/            audio files, anything `lake import` reads
  questions.json    hand-written searches (optional)
  reference.json    a human transcript of each clip, with times (optional: makes the rule-made searches)
```

```json
[{"kind": "detail", "clip": "tuesday.wav", "start": 81.0, "end": 84.5,
  "ask": "what did the plumber quote for the boiler", "key": "plumber boiler quote"},
 {"kind": "described", "clip": "tuesday.wav", "start": 20.0, "end": 34.0,
  "ask": "talking about moving the appointment"}]
```

`start` and `end` are seconds into the clip: for a detail the sentence that holds the answer,
for a description the stretch it describes. `reference.json` is
`{"tuesday.wav": {"seconds": 150, "segments": [{"start": 0.4, "end": 3.1, "text": "…"}]}}`.
The library is made in `myset/library`; your `~/Lake` is not touched. The rule-made searches
assume English.

```sh
python3 scripts/recall-bench/recall.py --misses 10 myset
```

## What this does not show

- **A worn Droplet.** The recordings come from table, room and camera microphones. Audio from a
  necklace under clothing, in a street or a car, will transcribe worse.
- **A real owner's searches.** The rule-made searches come from the right words by
  construction, and the hand-written ones are one person's guess at how people ask. How close
  that guess stays to the words that were said moves the detail numbers a great deal: an
  earlier wording of the meetings' details, with five to six in ten of its words said near the
  answer, was found 23 to 24 points less often by the same search.
- **A large library.** 845 clips, searched one set at a time. Years of use make thousands.
- **Other languages.** Everything here is English.
- **Timing to the second.** Caption times in the videos follow reading, not speech, and can be
  a second or two off (four in one video), which is why a detail gets 3 s of slack.

`python3 scripts/recall-bench/selftest.py` checks the scoring and the rule-made searches on an
invented set with a stand-in for `lake`; `bench.sh` runs it before it measures.
