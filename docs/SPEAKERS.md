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
   the segmentation counted.

The speaker stage hears exactly the track the recogniser hears
(`pipeline::asr_input`, after the audio cleanup in AUDIO-PREP.md). Turns
split transcript segments at word times; a single stray word is folded into
its neighbours.

## Accuracy and speed

Diarization error rate (pyannote.metrics, no collar, overlap scored), release
build, 4 CPU cores, including process start. Reproduce with
`scripts/speakers-bench/` (`prepare.py` builds the set from the
diarizers-community AMI and VoxConverse parquet files, `score.py` runs
`lake speakers --rttm` and scores it). Measured 2026-12-20:

| Set | Files | DER | Miss | False alarm | Confusion |
|---|---|---|---|---|---|
| AMI single distant mic, test: two 5 min windows of each of 16 meetings (far-field, 3 to 4 people, much overlap) | 30 | 20.85 % | 10.72 | 3.57 | 6.57 |
| VoxConverse dev, files up to 8 min (broadcast), first 34 | 34 | 6.35 % | 2.01 | 1.89 | 2.46 |
| **Both, 272 min** | 64 | **14.25 %** | | | |

Speed: 10x real time with other jobs on the machine, 23x alone.

The first version of this page reported 9.45 % on 171 minutes; that set held
six AMI meetings and proportionally more VoxConverse, and its script was not
kept. The two agree per corpus (AMI windows 20 to 30 %, VoxConverse well
under 10 %): the average depends on the mix. A chest-worn Droplet is much
closer to its wearer than AMI's table microphone, so expect the truth for
Droplet clips between the two rows; there is no labelled Droplet recording
yet to measure it on.

**Short clips** (AMI windows in which at least two people talk for 2 s or
more each; 103 of 12 s and 173 of 25 s):

| | DER, 12 s | DER, 25 s | Wrong number of speakers |
|---|---|---|---|
| As first shipped | 50.9 % | 45.7 % | 273 of 276 |
| With the cluster-size rule and slivers folded | 31.7 % | 30.7 % | 118 of 276 |

As first shipped, a clip under about 20 s always came out as one speaker:
a voice needed six prints to count and such a clip has fewer in total. Long
recordings are all but unaffected by both fixes (272 min: 14.28 % before,
14.25 % after).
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
after every correction. A speaker is
recognised when the cosine to a known print is at least 0.55 and at least
0.05 better than the next person; matches are one-to-one per memory. Between
0.40 and 0.55 the name is only offered as a suggestion in **Who is this?**.

Calibration on the same 44 files (108 clustered voices, 5,593 pairs of
different people): false matches 1.39 % at 0.40, 0.29 % at 0.50, **0.25 % at
0.55**, 0.21 % at 0.70. Only 4 same-person pairs across recordings exist in
this set (all at about 0.93), so the recognition rate needs real recordings
of the same people on different days before the threshold is final.

Naming rules: a name that matches a known person (any case) reuses them; a new
name makes a new person; **Rename everywhere** renames the person in every
memory; **This isn't X** forgets that match only; forgetting a person removes
the name from every memory where it was only recognised.

## Licences

| Model | Licence | Source |
|---|---|---|
| pyannote segmentation-3.0 | MIT | sherpa-onnx release `speaker-segmentation-models` |
| WeSpeaker ResNet34-LM (VoxCeleb) | CC BY 4.0 | sherpa-onnx release `speaker-recongition-models` |

CC BY 4.0 needs attribution: WeSpeaker (Wang et al.), trained on VoxCeleb.
