#!/usr/bin/env bash
# Copy Lake's update feed between a folder and the GitHub release tagged "feed".
# Used by .github/workflows/feed.yml; needs gh, signed in (GH_TOKEN), and
# GH_REPO or a clone to know the repository.
#
#   feed-sync.sh fetch <folder>   download the feed (creates the release the first time)
#   feed-sync.sh save <folder>    upload it, and check that GitHub now serves what was written
#
# save uploads channels.json last. It is the record feed.py works from, so a
# save that stops half way is repaired by running the same action again.
set -euo pipefail

cmd="${1:-}"; dir="${2:-}"
[[ "$cmd" =~ ^(fetch|save)$ && -n "$dir" ]] || { echo "usage: $0 fetch|save <folder>" >&2; exit 2; }

names() { gh release view feed --json assets --jq '.assets[].name'; }

case "$cmd" in
  fetch)
    mkdir -p "$dir"
    if [[ -n "$(find "$dir" -mindepth 1 -print -quit)" ]]; then
      echo "error: $dir is not empty" >&2; exit 1
    fi
    if ! gh release view feed --json tagName >/dev/null 2>&1; then
      # first use (if this was a network failure instead, create fails too, and so does the job)
      gh release create feed --target main --prerelease --latest=false \
        --title "Update feed (do not edit by hand)" \
        --notes "Lake's update channels. Changed only by the Update feed workflow (docs/RELEASING.md)."
    fi
    if names | grep -q '\.json$'; then
      gh release download feed --dir "$dir" --pattern '*.json'
    fi
    ls -l "$dir"
    ;;
  save)
    [[ -f "$dir/channels.json" ]] || { echo "error: $dir has no channels.json; nothing to save" >&2; exit 1; }
    first=()
    for f in "$dir"/*.json; do
      [[ "$(basename "$f")" == channels.json ]] || first+=("$f")
    done
    (( ${#first[@]} )) && gh release upload feed "${first[@]}" --clobber
    # a channel with nothing to serve has no file
    for c in stable beta; do
      if [[ ! -f "$dir/$c.json" ]] && names | grep -qx "$c.json"; then
        gh release delete-asset feed "$c.json" -y
      fi
    done
    gh release upload feed "$dir/channels.json" --clobber
    # what is on GitHub now must be what was just written
    check="$(mktemp -d)"
    trap 'rm -rf "$check"' EXIT
    gh release download feed --dir "$check" --pattern '*.json'
    for f in "$dir"/*.json; do
      cmp "$f" "$check/$(basename "$f")"
    done
    for c in stable beta; do
      [[ -f "$dir/$c.json" || ! -f "$check/$c.json" ]] || { echo "error: $c.json is still on GitHub" >&2; exit 1; }
    done
    echo "feed saved"
    ;;
esac
