# Stage 0: Droplet clips into Lake, and the measuring log

Until Lake syncs the Droplet itself, `scripts/droplet-stage0.py` does a whole sync in one run:

1. `droplet_sync.py pull` (droplet-device repo, `firmware/host/`) copies new clips over USB into
   `<library>/droplet/pulled/` as `<start>_<id>_L.opus` and `_R.opus`, one file per microphone.
2. Each new pair becomes one two-channel file, `<library>/droplet/joined/<start>_<id>.flac`
   (left = L, MIC1 at the top; right = R, MIC2 at the bottom; 16 kHz, the mics' own rate). The
   droplet_sync tags come along, including `DROPLET_PRESS_MS` (where the button press falls, from
   firmware with the press stamp).
3. `lake import` takes each joined file. Lake averages the two channels to mono for transcription
   only: the copy it stores (`source.flac` in the memory folder) keeps both channels.
4. A `sync` row goes into `<library>/stage0/log.csv`.

The example hook `hooks/examples/40-stage0-log.py` (copy it into `<library>/hooks/on-memory/` and
make it executable) adds a `memory` row per new memory to the same file: recording time (from the
file name; `time_estimated = yes` when the device had lost its clock), length, category and the
press position. One CSV per tester answers how often they sync, how many memories they keep, how
long and of what kind.

```
scripts/droplet-stage0.py [--library ~/Lake] [--droplet-sync PATH] [--lake lake] [--no-pull] [--no-import]
```

Needs `ffmpeg` (and `ffprobe` for the hook's press column) on PATH and droplet_sync's requirements.
`droplet_sync.py` is found from `--droplet-sync`, `$DROPLET_SYNC`, or `../droplet-device` next to
this repository. Re-running is safe: a pair is joined once, a joined file is imported once
(`<library>/droplet/imported.txt`, written after each successful import). Clips stay on the device;
`droplet_sync.py rm --pulled <library>/droplet/pulled` deletes the ones already copied.

Tested against the device simulator (`offload_sim`, droplet-device host tests) with whisper-tiny:
4 clips pulled, joined to stereo FLAC with their tags, imported, 5 CSV rows. Not yet run against a
real Droplet.
