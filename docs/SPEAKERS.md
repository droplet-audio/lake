# Speaker labels

Lake splits every memory into voices, labels the wearer of a Droplet as
**Me**, remembers the people you name and recognises them in later
recordings. Everything runs on the computer; the two models are permissively
licensed and download once (33 MB).

- Code: `crates/lake-ml/src/diarize.rs` (who speaks when),
  `crates/lake-audio/src/wearer.rs` (the two-mic physics),
  `crates/lake-core/src/speakers.rs` (labels, voice book, transcript split),
  `crates/lake-core/src/edit.rs` (`name_speaker`, `rename_voice`,
  `forget_voice`).
- Files: `<memory>/speakers.json` per memory, `<library>/voices.json` for the
  people Lake knows. Transcript segments carry `speaker` (the shown name) and
  `speaker_id` (`S1`, `S2`...).
- CLI: `lake models pull speakers`, `lake speakers <id|file> [--rttm]`,
  `lake name <id> S2 Anna` (`me` marks the wearer), `lake voices
  [--rename id name] [--forget id]`.
- App: speaker names open each turn in the transcript; click one for **Who is
  this?**. Settings → Speakers turns labelling off and lists the people Lake
  knows.
- Settings: `[models] speakers = true` in `lake.toml`.

## How it works

The pyannote 3.1 recipe, reimplemented in Rust on the ONNX Runtime that
sherpa-onnx already links (no Python, no PyTorch):

1. **Segmentation** (pyannote segmentation-3.0): 10 s windows every 1 s; per
   17 ms frame, which of up to three local speakers talk (overlap included).
2. **Voice prints** (WeSpeaker ResNet34-LM, VoxCeleb): for each local speaker,
   one print from the frames where they talk alone (all their frames if
   never alone), at least 0.4 s, on every second window.
3. **Clustering**: centroid-linkage agglomerative clustering, threshold 0.80
   on unit vectors; clusters with fewer prints than `max(2, 12 / every)`, or
   than a tenth of all the prints if that is less, are folded into the
   nearest large one. The second rule (pyannote's too) is what lets a short
   clip hold two people: a 12 s clip has about five prints in all.
4. **Reconstruction**: each window's local speakers are matched one-to-one to
   the clusters, windows are stacked, and each frame keeps as many speakers as
   the segmentation counted. A local speaker the one-to-one rule sends to a
   cluster it is too unlike to be (under 0.55 of the likeness expected for
   the speech in its print, see below) while its best cluster is more than
   0.15 better goes to the best one: when one cluster holds several people
   (the actors of a film on the television), the second of them in a window
   was otherwise pushed onto whoever was left, and film lines carried the
   wearer's name.
5. **One person, one voice**: two voices of the clip whose prints are at
   least 0.80 as alike as one person's two prints are expected to be are
   joined, most alike first, and the clip is rebuilt. Then a voice left with
   under a second of speech is folded into the one it is most like.

## How alike one voice is to itself

The cosine between two prints of the same voice depends on how much speech
each is made from. Measured with `scripts/speakers-bench/prints.py` on the 16
AMI test meetings (stretches of one person alone, cut from the reference
turns; same person a minute or more apart or in another meeting; different
people of one meeting):

| Speech in the two prints | Same person: 5 % / median / 95 % | Different people: median / 95 % |
|---|---|---|
| 1.5 s and 1.5 s | 0.12 / 0.33 / 0.54 | 0.08 / 0.25 |
| 3 s and 3 s | 0.29 / 0.50 / 0.67 | 0.10 / 0.29 |
| 3 s and 24 s | 0.42 / 0.65 / 0.77 | 0.11 / 0.32 |
| 6 s and 6 s | 0.40 / 0.64 / 0.78 | 0.10 / 0.32 |
| 12 s and 12 s | 0.57 / 0.74 / 0.84 | 0.12 / 0.35 |
| 24 s and 24 s | 0.70 / 0.84 / 0.90 | 0.12 / 0.37 |

The same-person median follows `sqrt(a / (a + 3.3) · b / (b + 3.3))` for
prints of `a` and `b` seconds (`speakers::expected_alike`), and the threshold
at which a same-person pair is missed as often as a different pair is taken
is about 0.55 of that at every length (0.19 for 1.5 s pairs, 0.46 for 24 s
pairs). Different people stay where they are. So no fixed threshold serves
both a five-minute talk and a five-second clip, and Lake judges every pair
of prints by the seconds behind them: joining voices inside a clip (0.80 of
the expected likeness), the forced matches of step 4 (0.55) and recognising
remembered people (0.62, see below). `speakers.json` keeps `print_s`, the
seconds of speech a speaker's print is made from, and `voices.json` keeps
`seconds` for every print a person was taught.

The first versions used 0.55 across recordings and 0.68 between the window
prints of a clip whatever the length. On the first real Droplet clips
(twelve bench tests, 2026-12-17 and 12-20) that split the wearer's voice in
two inside short clips and recognised him, once named, in 2 of the 9 other
clips he speaks in.

The speaker stage hears exactly the track the recogniser hears
(`pipeline::asr_input`, after the audio cleanup in AUDIO-PREP.md). Turns
split transcript segments at word times; a single stray word is folded into
its neighbours.

## Accuracy and speed

Diarization error rate (pyannote.metrics, no collar, overlap scored), release
build, 4 CPU cores, including process start. Reproduce with
`scripts/speakers-bench/` (`prepare.py` builds the set from the
diarizers-community AMI and VoxConverse parquet files, `score.py` runs
`lake speakers --rttm` and scores it). Measured 2026-12-21:

| Set | Files | DER | Miss | False alarm | Confusion |
|---|---|---|---|---|---|
| AMI single distant mic, test: two 5 min windows of each of 16 meetings (far-field, 3 to 4 people, much overlap) | 30 | 20.39 % | 10.90 | 3.53 | 5.96 |
| VoxConverse dev, files up to 8 min (broadcast), first 34 | 34 | 6.32 % | 2.10 | 1.86 | 2.36 |
| **Both, 272 min** | 64 | **14.0 %** | | | |

Speed: 16x real time with other jobs on the machine, 23x alone.

Before voices were judged by their seconds of speech (2026-12-20) the same
files gave 20.85 %, 6.35 % and 14.25 %. The first version of this page
reported 9.45 % on 171 minutes; that set held
six AMI meetings and proportionally more VoxConverse, and its script was not
kept. The two agree per corpus (AMI windows 20 to 30 %, VoxConverse well
under 10 %): the average depends on the mix. A chest-worn Droplet is much
closer to its wearer than AMI's table microphone, so expect the truth for
Droplet clips between the two rows; there is no labelled Droplet recording
yet to measure it on.

**Short clips** of the AMI meetings, 12 s and 25 s: `short`, in which at
least two people talk for 2 s or more each (103 and 173 clips), and `solo`,
in which one person talks for 3 s or more and nobody else for more than
0.3 s in all (128 and 95 clips; a note to self, where a second voice found
is one voice split in two):

| | solo 12 s | solo 25 s | short 12 s | short 25 s | Wrong number of speakers |
|---|---|---|---|---|---|
| As first shipped (short only) | | | 50.9 % | 45.7 % | 273 of 276 |
| With the cluster-size rule and slivers folded (2026-12-20) | 9.26 % | 12.31 % | 31.65 % | 30.72 % | 21 of 223 solo, 118 of 276 short |
| With voices judged by their seconds of speech (2026-12-21) | 7.82 % | 11.66 % | 31.85 % | 29.08 % | 7 of 223 solo, 122 of 276 short |

As first shipped, a clip under about 20 s always came out as one speaker:
a voice needed six prints to count and such a clip has fewer in total. The
fix for that let one voice come out as two, which the `short` set cannot
show (every clip in it holds two people); `solo` was added for it. Joining
voices by the speech behind their prints takes the split voices from 21 to
7. Its cost is in the 12 s clips of two or more people: 11 more of the 103
lose a person who says little (wrong number of speakers 39 to 50), against 7
fewer of the 173 at 25 s (79 to 72). A stricter `--same-voice 0.9` gave
about the same on the solo sets and lost a person in fewer short clips in
the Python prototype of this step, but leaves split the two real Droplet
clips that showed the problem (one man, heard as two); 0.80 joins them.
Short far-field clips remain hard: a third of the speech time is still
wrong, mostly overlap that is missed.

Against sherpa-onnx's built-in diarizer with the same two models (from the
first measurement, 11 files, 50 min; not repeated in the review):

| System | DER |
|---|---|
| Lake | **10.71 %** |
| sherpa-onnx, threshold 0.6 / 0.8 / 1.0 / 1.2 | 22.52 / 15.64 / 17.07 / 51.38 % |

Choices measured on the first set with a Python prototype (not repeated in
the review):

- Print every window 9.44 %, every 2nd 9.42 % (shipped, half the work), every
  3rd 9.68 %, every 5th 12.2 %.
- Other embedding models at every 3rd window: CAM++ (VoxCeleb) 18.7 %,
  3D-Speaker CAM++ 18.6 %, TitaNet-small 19.3 %. ResNet34-LM wins by far.
- Centering the prints and a k-means refinement pass did not help.
- The hardest files are AMI far-field windows (20 to 30 %); a chest-worn
  Droplet is much closer to its wearer than that.

A 125 s file: segmentation 1.1 s, prints 4.0 s; prints dominate, so they run
on all cores.

## Me: the wearer from two microphones

A Droplet's MIC1 (top, left channel) and MIC2 (right) are 37.7 mm apart on
the chest. The wearer's mouth is above both, so their voice reaches MIC1
first by up to about 110 µs, is louder in MIC1, and is the loudest voice in
the clip. Anyone across the table arrives nearly broadside (delay near zero)
and quieter.

Per 32 ms frame (`wearer::frames`): GCC-PHAT delay on 200 Hz to 4 kHz with 8x
upsampling, MIC1-over-MIC2 level, overall level, coherence. Per voice: medians
over loud, coherent frames where that voice talks alone. Score:

```
0.60 · σ((lead_us − 55) / 15)               MIC1 leads, as from above
     · σ((150 − lead_us) / 10)              ... but no further than 37.7 mm allows
+ 0.25 · σ((level_rel_to_loudest + 4) / 2)   the loudest voice
+ 0.15 · σ((MIC1/MIC2 dB − others − 0.5)/0.4) nearer the top mic than others
× min(frames / 60, 1)                        less than ~1 s: trust it less
```

A voice with score ≥ 0.75 is Me from the microphones alone. With at least
4 s of speech it also teaches the wearer's voice print, so phone recordings
and imports find Me by voice. **These weights come from the geometry and from
synthetic tests (`wearer.rs` tests: wearer, far voice, voice from below, hum,
full scale), not yet from real Droplet clips.** The only real clips so far
(nine, 2026-12-20) were recorded with the board lying on a desk: the leads
measured −31 to +70 µs and no voice was called Me, which is right for a
board nobody wears. The rule is unproven until a clip is recorded on the
chest. `lake speakers <id>` prints the
cues per speaker; check them on real clips and adjust. If the microphones get
it wrong, naming that speaker anything else unlearns the wearer print.

## Recognising people

`voices.json` keeps, per named person, the print each speaker of each memory
taught it (`taught`, at most the latest 20, keyed `<memory id>/<speaker id>`);
the person's print is their mean. So teaching is counted once however often a
memory's speaker stage runs (the stage first takes back what that memory
taught, and does not recognise a voice by its own earlier print), and a
correction takes a print back exactly: rename a speaker and the old name
loses that print, clear the name and the voice is forgotten if this was its
only recording. Memories that had merely recognised a voice are checked again
after every correction.

A speaker is recognised when the cosine to the most alike known print is at
least `match_threshold` and at least 0.05 better than the next person. The
threshold follows the speech both prints are made from (the section "How
alike one voice is to itself"): 0.62 of the likeness expected of one voice,
never above 0.55 and never under a floor. The floor is 0.40 while Lake knows
one or two voices and rises by 0.035 each time that number doubles (0.435 at
four, 0.47 at eight, 0.505 at sixteen), because every known voice is one more
chance for a stranger's few seconds to look like somebody. Speakers of one
memory recognised as the same person become one speaker. A name once
recognised is kept while the pair still passes the threshold of a single
known voice, so learning more people does not take names away.

Measured with `scripts/speakers-bench/recognise.py` (16 AMI meetings: the
people of two five-minute windows are the known voices, 16 of them, and the
speakers of the 12 s and 25 s clips cut elsewhere in other meetings' rooms
are named; each is also tried with their own entry removed, as a stranger):

| speech in the clip | rule       | named right | named wrong | strangers named |
|--------------------|------------|-------------|-------------|-----------------|
| under 2.5 s        | fixed 0.55 | 29.7 %      | 2.7 %       | 2.7 %           |
|                    | by seconds | 41.4 %      | 6.3 %       | 8.1 %           |
| 2.5 to 5 s         | fixed 0.55 | 70.9 %      | 1.6 %       | 2.4 %           |
|                    | by seconds | 75.6 %      | 1.6 %       | 4.7 %           |
| 5 to 10 s          | fixed 0.55 | 89.4 %      | 1.6 %       | 2.1 %           |
|                    | by seconds | 91.5 %      | 1.6 %       | 3.7 %           |
| 10 s and more      | fixed 0.55 | 99.0 %      | 0.0 %       | 2.1 %           |
|                    | by seconds | 99.0 %      | 0.0 %       | 2.4 %           |
| all (715)          | fixed 0.55 | 80.7 %      | 1.1 %       | 2.2 %           |
|                    | by seconds | 83.9 %      | 1.7 %       | 4.1 %           |

Sixteen known voices is the hard case. With one or two (a new library), the
same clips under 5 s give 72 % named right against 52 % with the fixed rule,
and under 3 in 100 strangers named; without the rising floor, sixteen voices
gave 12 in 100 strangers under 5 s a name. These two figures come from a
Python copy of the rule over the same prints, not from the script above. The
set is meeting-room speech from one corpus: the rule needs checking again
on real Droplet recordings of the same people on different days.

Naming rules: a name that matches a known person (any case) reuses them; a new
name makes a new person; **Rename everywhere** renames the person in every
memory; **This isn't X** forgets that match only; forgetting a person removes
the name from every memory where it was only recognised.

Forgetting a person (`lake voices --forget <id>`, Settings → Speakers) also
removes their voice print from the library: from `voices.json` and from the
`speakers.json` of every memory that carried the print under their name,
the deleted memories still in `trash/` included. A name typed into a memory
stays there, on a speaker without a print. Such a speaker can be named
again, which makes the person known by name only: Lake has no print to
recognise them by until a memory they are named in goes through the speaker
stage again (`lake speakers <id>`). The stage keeps a typed name whose
print is gone by when that speaker talks, and makes a print from the
recording only if Lake knows the voice at that moment; a forgotten voice
stays without one. Where the forgotten voice was merely recognised, a run of
the stage makes a print for it as for any unnamed speaker.

## Licences

| Model | Licence | Source |
|---|---|---|
| pyannote segmentation-3.0 | MIT | sherpa-onnx release `speaker-segmentation-models` |
| WeSpeaker ResNet34-LM (VoxCeleb) | CC BY 4.0 | sherpa-onnx release `speaker-recongition-models` |

CC BY 4.0 needs attribution: WeSpeaker (Wang et al.), trained on VoxCeleb.
