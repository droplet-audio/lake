# Audio preparation before transcription

Lake cleans the audio before the recogniser hears it: steady hum out, rumble
out, a Droplet's two mics merged into one track, steady background noise
turned down. The recording in the library is never changed; this only shapes
the 16 kHz track that goes to the VAD and the recogniser (and to anything
else that listens, such as speaker labels: `pipeline::asr_input`).

Code: `crates/lake-audio/src/prep.rs` (pure Rust, no model, no download).
Settings: `[audio]` in `lake.toml`, and **Settings → Models → Clean up audio
before transcribing** in the app. Try it on a file: `lake prep clip.flac`
writes `clip.clean.wav`; `lake prep --compare --droplet --out DIR`
transcribes every Droplet clip with and without cleaning and prints both word
counts (nothing in the library changes).

## Result

Word error rate through Lake's own path (RMS normalisation, Silero VAD,
Parakeet TDT 0.6B v3 int8, the parameters in `lake-ml/src/sherpa.rs`), on two
independently generated sets of eight Droplet-like scenes of about 4 minutes
each (about 650 reference words per scene). "Before" is the plain channel
average; "after" is `lake prep` as shipped. Measured again on 2026-12-20 in
the review of this code; the numbers first published here did not all
reproduce (see "What the review changed" below).

| Scene | Before (set 1 / set 2) | After (set 1 / set 2) |
|---|---|---|
| Clean speech, no noise | 2.9 / 3.0 % | 3.4 / 2.0 % |
| Quiet room with a 345 + 690 Hz lamp hum | 3.2 / 2.9 % | 3.0 / 2.3 % |
| Quiet room, no hum | 3.5 / 2.7 % | 3.2 / 2.7 % |
| Partner at 1 m (reverberant) in the hum room | 36.4 / 38.3 % | 16.9 / 18.9 % |
| TV playing music, hum | 4.9 / 4.3 % | 6.1 / 2.9 % |
| Café babble | 13.0 / 14.8 % | 14.9 / 10.8 % |
| Lapel rubbing one port, hum | 11.9 / 14.9 % | 4.7 / 2.7 % |
| Mains hum (60 Hz + harmonics) and a fan | 15.7 / 14.8 % | 7.0 / 10.2 % |
| **Mean of all 16** | **11.7 %** | **7.0 %** |

How to read it. One reference word is 0.15 %, but the two sets of the same
scene differ by up to 4 points, so **a difference under about 3 points in one
scene is noise**. What is outside the noise: the partner at 1 m (errors
halved), rubbing on one port (cut to a third or less) and mains hum with a
fan (cut by a third to a half). Clean speech, the two quiet rooms, TV music
and the café are unchanged within the noise. Cost: 1.5 to 2 s on one core for
4 minutes of stereo audio (`lake prep`, release build, including decoding).

On Andras's nine real Droplet clips (2026-12-20, the board lying on a desk)
cleaning changed the word count from 680 to 684: no measurable difference,
which is what the bench predicts for a quiet room.

### Which step does what

Each step alone, same bench (`VARIANTS=hum_hpf,hum_hpf_nr,merge_only,merge_norej_nr`):

| Scene (sets averaged) | Plain average | + hum, high-pass | + noise reduction, no merge | Merge, no noise reduction | Merge without the one-mic rule + noise reduction | **Shipped** |
|---|---|---|---|---|---|---|
| Quiet room with hum (2) | 3.0 % | 3.4 % | 3.4 % | 2.2 % | 3.0 % | 2.7 % |
| Partner at 1 m (2) | 37.3 % | 25.9 % | 15.2 % | 26.8 % | 15.4 % | 17.9 % |
| TV music (4) | 4.0 % | 3.6 % | 3.5 % | 2.8 % | 2.7 % | 3.6 % |
| Café babble (4) | 13.9 % | 13.6 % | 16.5 % | 12.0 % | 14.2 % | 12.8 % |
| Lapel rub (2) | 13.4 % | 12.9 % | 14.7 % | 2.9 % | 14.4 % | 3.7 % |
| Mains hum and fan (2) | 15.2 % | 15.6 % | 9.1 % | 11.4 % | 7.4 % | 8.6 % |

(The number in brackets is how many scene sets were averaged; the first four
columns after the plain average are the Python prototypes in `variants.py`,
"shipped" is the Rust build.) Every step is there for a reason the numbers
show:

- **Hum and high-pass** matter through the level: without them the partner's
  quiet speech reaches the VAD under the hum (37 → 26 %).
- **Noise reduction** is what makes the far partner and the fan scene work
  (26 → 15 % and 16 → 9 %). It has a cost in babble, which is not steady
  noise: about 3 points in the café on a single channel (13.6 → 16.5 %).
- **The two-mic merge** takes that cost back on a Droplet (café 12.8 %
  shipped) and is the whole of the gain when something touches a port
  (13 → 3 %).
- **The one-mic rule** is that gain (14.4 % without it, 3.7 % with), and it
  costs about 2.5 points for the far partner (15.4 → 17.9 %).

So an ordinary mono import recorded in a café is the one case where cleaning
measurably hurts, by about 3 points. `denoise = false` in `[audio]` turns
that step off.

### What the review changed

- **The recogniser hears 0.5 s around each speech region.** The largest
  source of error on this bench was not noise: Parakeet returned nothing at
  all for some regions that open directly on a word (the VAD cuts close), so
  whole sentences vanished, different ones in every variant. A tenth of a
  second of lead-in brings them back. With it the uncleaned average fell
  from 15.1 % to 11.7 % and the cleaned one from 8.6 % to 7.0 %. The earlier
  table here (16.8 % → 8.2 %) was measured without it, and its gains in the
  quiet rooms and the café were mostly this lottery, not cleaning.
- The first version of this page said every noisy scene improved on both
  sets. Measured again, café and quiet-no-hum were worse after cleaning on
  set 1 (18.6 vs 14.9 % and 8.2 vs 5.3 %), again from dropped sentences.
- Noise reduction on an hours-long import runs block by block, with output
  identical to the whole-clip result (unit test); a 2-hour mono recording
  peaked at 4.0 GB before and 1.3 GB after, in 17 s instead of 29 s.

## What it does, and why each step is there

1. **Resample** every channel to 16 kHz.
2. **Hum lines.** A long-window spectrum (16384 points, 1 Hz bins) of the
   channel average; a line counts when its median power stands 8 dB over the
   median of its ±12 Hz neighbourhood and it stands out in 70 % of the 1 s
   segments. Each line (up to 16, 40 Hz to 4 kHz) gets a 4 Hz wide notch, run
   forward and backward (zero phase). On the bench it found exactly 345.1 and
   690.0 Hz in the lamp scenes, 60/120/180/240/300 Hz in the mains scene, and
   nothing in the others. Speech never holds a pitch for 70 % of a clip, so a
   voice is not notched (unit test: a 1 kHz tone on 2 s in 8 passes untouched).
3. **High-pass at 70 Hz** (2nd-order Butterworth, zero phase). Rumble and
   handling noise below speech otherwise decide the level the VAD hears. This
   alone took the quiet-room scene from 5.5 % to 2.4 %.
4. **Two mics into one** (Droplet clips only: synced into
   `<library>/droplet/`, or named `Droplet …`). STFT 512/128. The second mic
   is gain matched (±3 dB) and time aligned by the dominant source's delay
   (GCC-PHAT over the loud frames of each second, median over 7 s); the pair is
   summed with each mic weighted by the inverse of its own noise floor; and in
   any time-frequency cell where one mic is more than 9 dB louder than the
   other, the louder one is faded out over the next 6 dB. Cloth on a
   port, a finger or wind make one port much louder. So does ordinary room
   sound in single cells (the two ports hear different mixes of reflections):
   on real clips the rule fires on 10 to 16 % of the loud cells, where it
   simply takes the quieter mic. With the rule off, rubbing costs 11 points and the
   far partner gains 2.5 (table above). Ordinary
   stereo files (music, a podcast with panned voices) are averaged as before,
   because this rule would drop a voice panned hard to one side.
5. **Stationary noise reduction.** Per frequency bin, the noise is the 15th
   percentile of power over a 4 s window (every 0.5 s, interpolated), times
   1.875, which is still about 5 dB under the mean noise power (so
   the gain is gentler than a textbook Wiener filter; the factor was tuned
   on the bench, not derived); the gain is Wiener with a decision-directed a-priori SNR
   (α = 0.98), never below -12 dB. A gentle floor matters: the recogniser is
   trained on noisy speech and is hurt more by holes and musical noise than by
   noise.

Nothing adds delay: sample *i* out is sample *i* in, so word times still
point into the source file.

## What was tried and not shipped

Permissively licensed neural enhancers, run through sherpa-onnx (already a
Lake dependency) after the same hum and merge steps, set 1:

| Scene | Lake prep | GTCRN (MIT) | DPDFNet baseline (Apache-2.0) | DPDFNet-2 (Apache-2.0) |
|---|---|---|---|---|
| Hum room | 2.4 % | 4.1 % | 3.5 % | 4.3 % |
| Partner at 1 m | 36.6 % | 46.0 % | 47.0 % | 45.1 % |
| TV music | 2.0 % | 6.7 % | 6.1 % | 5.0 % |
| Café | 9.5 % | 25.9 % | | |
| CPU for 4 min | 6 s (Python prototype) | 21 s | 29 s | 53 s |

All three made more errors than the DSP in every scene tried, and they cost
4 to 10 times as much (the run was stopped after the café row). They are
tuned for listeners, and their artefacts cost the recogniser more than the
noise they remove. If Lake later wants a cleaner track to listen to, they are
the place to start; for transcription they are not.

## The bench

`scripts/audio-prep-bench/bench.sh` rebuilds everything here: it downloads
the models and speech (about 0.7 GB, once, into `~/.cache/lake-audio-bench`),
synthesises the scenes and prints the table. Add variants in `variants.py`
(`VARIANTS=base,rust,m_hum_gtcrn bench.sh`).

How the scenes are made (`scenes.py`), with levels from
`droplet-device/docs/review/audio.md` and the Dec 2026 clip measurements:

- Speech: 40 conversational sentences from the Piper LibriTTS-R voice (40
  different speakers, reference = the text) plus three LibriSpeech excerpts
  and JFK (reference = Parakeet on the clean recording), with 0.8 to 2.5 s
  gaps.
- Wearer: -48 dBFS on MIC1; MIC2 1.7 samples later and 1.3 dB quieter
  (end-fire, 37.7 mm). Partner: -60 dBFS, broadside, RT60 0.4 s.
- Floor: diffuse 1/f room noise with the two-mic coherence of 38 mm spacing,
  -67 dBFS, plus independent mic self-noise; lamp hum 345 + 690 Hz at -67 dBFS
  (together the -64 dBFS floor measured in Droplet clips).
- Café: six reverberant voices at -56 dBFS. TV: music at -54 dBFS. Rub:
  40-700 Hz bursts at -32 dBFS on MIC1. Mains: 60 Hz and harmonics plus a
  -58 dBFS fan.
- Each channel then goes through libopus CELT 40 kbit/s at 16 kHz (as the
  firmware), +18 dB and clamping (as Lake's sync).

Limits: synthetic rooms are not real ones. Real Droplet clips are the check
that matters (`lake prep --compare --droplet`); there is no reference text
for them, so the word count and reading the two transcripts side by side are
the measure.
