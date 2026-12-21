#!/usr/bin/env bash
# Cut a Lake release from a terminal: the same as Actions > Cut release > Run workflow.
#
#   just release patch            0.1.2 -> 0.1.3, to Stable
#   just release minor            0.1.2 -> 0.2.0
#   just release 0.3.0-beta.1 beta    an exact version, to Beta only
#
# Everything happens on GitHub (.github/workflows/cut-release.yml): the version
# and changelog commit, the tag, the builds, signing (it waits for your
# approval), publishing and the channel. Nothing in this clone changes.
set -euo pipefail

what="${1:-}"
channel="${2:-stable}"
if [[ -z "$what" || ! "$channel" =~ ^(stable|beta)$ ]]; then
  echo "usage: just release patch|minor|major|<version> [stable|beta]" >&2
  exit 2
fi
command -v gh >/dev/null || { echo "error: GitHub's command line tool is missing: brew install gh" >&2; exit 1; }

cd "$(git rev-parse --show-toplevel)"
repo="${LAKE_REPO:-$(git remote get-url origin | sed -E 's#(git@github.com:|https://github.com/)##; s#\.git$##')}"
case "$what" in
  patch|minor|major) fields=(-f "bump=$what") ;;
  *) fields=(-f "version=${what#v}") ;;
esac
gh workflow run cut-release.yml -R "$repo" --ref main "${fields[@]}" -f "channel=$channel"
echo "Started. Approve the signing job when GitHub asks:"
echo "  https://github.com/$repo/actions/workflows/cut-release.yml"
