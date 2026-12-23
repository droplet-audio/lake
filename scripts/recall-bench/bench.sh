#!/usr/bin/env bash
# Recall benchmark, start to finish: real recordings are cut into clips, imported
# by Lake and searched for, and the answers are scored against the human
# transcripts. See docs/RECALL.md.
#
#   scripts/recall-bench/bench.sh                 # all three sets
#   scripts/recall-bench/bench.sh videos          # the smallest one
#   LAKE_BIN=/path/to/lake LABEL=mine scripts/recall-bench/bench.sh
#   JOBS=3 scripts/recall-bench/bench.sh          # three imports at a time (default 2)
#   PART=tune scripts/recall-bench/bench.sh       # only the searches to tune a search on (held-out: the rest)
#
# Downloads 12 GB once into $BENCH (default ~/.cache/lake-recall-bench): 6.6 GB
# for the conversations, 2.7 GB for the videos, 2.7 GB for the meetings, and
# Lake's own models (1.1 GB). The first run sends 35 hours of audio through
# `lake import`, about three hours on four cores. A later run, or another build
# of Lake, reuses the library: it makes its own index over it and runs only the
# searches again.
# Results: the printed tables and $BENCH/<set>/results-$LABEL.json.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
export BENCH="${BENCH:-$HOME/.cache/lake-recall-bench}"
export LAKE_BIN="${LAKE_BIN:-$ROOT/target/release/lake}"
SETS="${*:-conversations videos meetings}"
HF=https://huggingface.co/datasets
get() { # url dest: download once; a broken download continues where it stopped
  if [ ! -s "$2" ]; then curl -fL --retry 3 -C - -o "$2.part" "$1" && mv "$2.part" "$2"; fi
}

python3 "$HERE/selftest.py"
PY=python3 # cutting the clips needs two packages; without them they go into $BENCH, not into your Python
if ! python3 -c "import pyarrow, soundfile" 2>/dev/null; then
  echo "== python packages: pyarrow and soundfile, into $BENCH/venv"
  mkdir -p "$BENCH"
  [ -x "$BENCH/venv/bin/python" ] || python3 -m venv "$BENCH/venv"
  "$BENCH/venv/bin/python" -m pip install -q pyarrow soundfile
  PY="$BENCH/venv/bin/python"
fi

for set in $SETS; do
  D="$BENCH/data/$set"
  mkdir -p "$D"
  case "$set" in
    conversations)
      echo "== conversations: Santa Barbara Corpus of Spoken American English (CC BY-ND 3.0), 6.6 GB"
      for i in 00 01 02 03 04 05 06 07 08 09 10 11 12 13 14; do
        get "$HF/dklement/SBCSAE/resolve/d14a73294998ab844199c2fdc21c6d72d43ebe25/data/test-000$i-of-00015.parquet" "$D/test-000$i-of-00015.parquet"
      done ;;
    videos)
      echo "== videos: YODAS2, English videos with uploaded captions (CC BY 4.0), 2.7 GB"
      for s in 00000000 00000001; do
        get "$HF/espnet/yodas2.1/resolve/1b8ee741784192802c676d3a168eb5f6bbda5059/data/en000/text/$s.json" "$D/$s.json"
        get "$HF/espnet/yodas2.1/resolve/1b8ee741784192802c676d3a168eb5f6bbda5059/data/en000/audio/$s.tar.gz" "$D/$s.tar.gz"
      done ;;
    meetings)
      echo "== meetings: NOTSOFAR-1 recorded meetings, one room microphone each (CC BY 4.0), 2.7 GB"
      while read -r m <&3; do # a line of meetings.txt is a meeting's folder; its last part names the files here
        get "$HF/microsoft/NOTSOFAR/resolve/ba8fd0f034ce185fe4d24f47e53b4b8194795f07/benchmark-datasets/$m/gt_transcription.json" "$D/${m##*/}.json"
        get "$HF/microsoft/NOTSOFAR/resolve/ba8fd0f034ce185fe4d24f47e53b4b8194795f07/benchmark-datasets/$m/sc_meetup_0/ch0.wav" "$D/${m##*/}.wav"
      done 3< "$HERE/sets/meetings/meetings.txt" ;;
    *) echo "unknown set: $set (there are: conversations, videos, meetings)" >&2; exit 2 ;;
  esac
done

echo "== clips and questions"
# shellcheck disable=SC2086
"$PY" "$HERE/prepare.py" $SETS

if [ ! -x "$LAKE_BIN" ]; then
  echo "== building lake"
  (cd "$ROOT" && cargo build --release -q -p lake-cli)
fi
FOLDERS=()
for set in $SETS; do FOLDERS+=("$BENCH/$set"); done
python3 "$HERE/recall.py" --models "$BENCH/models" --jobs "${JOBS:-2}" --label "${LABEL:-lake}" --part "${PART:-all}" "${FOLDERS[@]}"
