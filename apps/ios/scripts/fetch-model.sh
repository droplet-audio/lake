#!/bin/bash
# Fetches the speech model the iOS app carries (Parakeet TDT 0.6B v3 as
# Core ML, CC-BY-4.0, about 630 MB) into apps/ios/Models, which is not in
# git. This is the build's one download; the app itself makes no network
# request (docs/NETWORK.md).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="FluidInference/parakeet-tdt-0.6b-v3-coreml"
# a fixed revision, so every build carries the same model
rev="7dd20fe6b1797d35f5e3307e8b1732d9a178edfe"
out="$here/Models/parakeet-v3"
base="https://huggingface.co"
mkdir -p "$out"

if [ -f "$out/.revision" ] && [ "$(cat "$out/.revision")" = "$rev" ]; then
    echo "speech model: already here"
    exit 0
fi

fetch() { # path in the repository
    mkdir -p "$(dirname "$out/$1")"
    curl -fL --retry 3 -C - --progress-bar -o "$out/$1" "$base/$repo/resolve/$rev/$1"
}

for dir in Preprocessor.mlmodelc Encoder.mlmodelc Decoder.mlmodelc JointDecisionv3.mlmodelc; do
    echo "speech model: $dir"
    files=$(curl -fsSL "$base/api/models/$repo/tree/$rev/$dir?recursive=true" |
        /usr/bin/python3 -c 'import json,sys; print("\n".join(f["path"] for f in json.load(sys.stdin) if f["type"]=="file"))')
    [ -n "$files" ] || { echo "speech model: could not list $dir" >&2; exit 1; }
    while IFS= read -r f; do fetch "$f"; done <<<"$files"
done
fetch parakeet_vocab.json
echo "$rev" >"$out/.revision"
echo "speech model: ready in $out"
