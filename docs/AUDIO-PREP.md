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
average Lake used until now; "after" is `lake prep` as shipped.

| Scene | Before (set 1 / set 2) | After (set 1 / set 2) |
|---|---|---|
| Clean speech, no noise | 1.8 / 2.3 % | 3.0 / 2.4 % |
| Quiet room with a 345 + 690 Hz lamp hum | 4.0 / 3.8 % | 2.1 / 2.0 % |
| Quiet room, no hum | 5.5 / 6.2 % | 2.3 / 2.6 % |
| Partner at 1 m (reverberant) in the hum room | 81.2 / 53.4 % | 39.3 / 20.7 % |
| TV playing music, hum | 7.2 / 4.9 % | 4.1 / 3.4 % |
| Café babble | 17.1 / 16.6 % | 12.0 / 10.2 % |
| Lapel rubbing one port, hum | 12.3 / 15.4 % | 4.6 / 3.4 % |
| Mains hum (60 Hz + harmonics) and a fan | 17.4 / 19.8 % | 9.6 / 9.9 % |
| **Mean of all 16** | **16.8 %** | **8.2 %** |

One reference word is 0.15 %, so differences of about 1 % are noise: clean
speech moved by +1.2 and +0.1 points (8 and 1 words), every other scene
improved on both sets. Cost: 1.5 to 2 s on one
core for 4 minutes of stereo audio (`lake prep`, release build, including
decoding).

The partner case gains the most because of the level: before, the whole-clip
RMS was set by the noise floor and hum, so the partner's speech reached the
VAD too quiet and most of it was dropped (59 s of speech kept out of 190 s).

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
   other, the louder one is faded out over the next 6 dB. The ports are 38 mm
   apart, so no sound in the room differs by 9 dB between them; cloth on a
   port, a finger or wind does. Thresholds swept: 9 dB beat 12 dB and off on
   café (9.5 vs 13.6 vs 14.0 %) and rub (5.2 vs 7.0 vs 15.9 %); off was 1.5 to
   3 points better for the partner, a smaller loss than the gains. Ordinary
   stereo files (music, a podcast with panned voices) are averaged as before,
   because this rule would drop a voice panned hard to one side.
5. **Stationary noise reduction.** Per frequency bin, the noise is the 15th
   percentile of power over a 4 s window (every 0.5 s, interpolated), lifted to
   the mean; the gain is Wiener with a decision-directed a-priori SNR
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
