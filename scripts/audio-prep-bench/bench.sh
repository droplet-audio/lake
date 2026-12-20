#!/usr/bin/env bash
# Audio preparation test bench: Droplet-like two-mic scenes, scored by word
# error rate through Lake's own path (RMS normalise -> Silero VAD -> Parakeet
# TDT 0.6B v3 int8, same parameters as lake-ml/src/sherpa.rs).
#
#   scripts/audio-prep-bench/bench.sh                      # plain average vs Lake's prep, both scene sets
#   VARIANTS=base,rust,m_hum_gtcrn scripts/audio-prep-bench/bench.sh
#
# Downloads ~0.7 GB once into $BENCH (default ~/.cache/lake-audio-bench).
# Results: $BENCH/results.json and the printed table. See docs/AUDIO-PREP.md.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
export BENCH="${BENCH:-$HOME/.cache/lake-audio-bench}"
export LAKE_BIN="${LAKE_BIN:-$ROOT/target/release/lake}"
VARIANTS="${VARIANTS:-base,rust}"
SCENES="${SCENES:-clean,quiet_hum,quiet_nohum,partner_hum,tv_music,cafe,rub,mains_fan}"
mkdir -p "$BENCH"/{models,corpus,utt,out}
REL=https://github.com/k2-fsa/sherpa-onnx/releases/download
get() { # url dest: download once
  if [ ! -s "$2" ]; then curl -fL --retry 3 -o "$2.part" "$1" && mv "$2.part" "$2"; fi
}

echo "== python packages"
python3 -m pip install -q "sherpa-onnx==2.0.4" numpy scipy soundfile jiwer
[ -x "$BENCH/ttsenv/bin/python" ] || { python3 -m venv "$BENCH/ttsenv"; "$BENCH/ttsenv/bin/pip" install -q "sherpa-onnx==1.12.40" numpy scipy soundfile; }

echo "== models (Parakeet CC-BY-4.0, Silero MIT, GTCRN MIT, DPDFNet Apache-2.0, Piper LibriTTS-R voice)"
M="$BENCH/models"
[ -d "$M/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8" ] || curl -fL "$REL/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2" | tar xj -C "$M"
get "$REL/asr-models/silero_vad.onnx" "$M/silero_vad.onnx"
for f in gtcrn_simple.onnx dpdfnet_baseline.onnx dpdfnet2.onnx; do get "$REL/speech-enhancement-models/$f" "$M/$f"; done
[ -d "$M/vits-piper-en_US-libritts_r-medium" ] || curl -fL "$REL/tts-models/vits-piper-en_US-libritts_r-medium.tar.bz2" | tar xj -C "$M"

echo "== speech and music (LibriSpeech excerpts CC-BY-4.0 and music from librosa/data, JFK from openai/whisper)"
C="$BENCH/corpus"
for f in 5703-47212-0000 3436-172162-0000 198-209-0000 Kevin_MacLeod_-_Vibe_Ace admiralbob77_-_Choice_-_Drum-bass; do
  get "https://raw.githubusercontent.com/librosa/data/main/audio/$f.hq.ogg" "$C/$f.ogg"
done
get https://raw.githubusercontent.com/openai/whisper/main/tests/jfk.flac "$C/jfk.flac"

cd "$BENCH"
[ -s utt/tts39.wav ] || "$BENCH/ttsenv/bin/python" "$HERE/tts.py"
[ -s utt/jfk.txt ] || python3 "$HERE/refs.py"
echo "== scenes"
python3 "$HERE/scenes.py" 7 scenes
python3 "$HERE/scenes.py" 8 scenes2
echo "== building lake"
(cd "$ROOT" && cargo build --release -q -p lake-cli --no-default-features)
for set in scenes scenes2; do
  echo "== $set"
  SC=$set python3 "$HERE/run.py" "$SCENES" "$VARIANTS"
done
