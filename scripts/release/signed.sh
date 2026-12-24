#!/usr/bin/env bash
# Says whether this run's sign job succeeded: "true" or "false", one line.
#
# cut-release.yml publishes on this answer. It cannot go by the result of
# "Build and sign" as a whole, nor by an output of it: a build that got no
# machine at first and was built again leaves a cancelled job behind, the
# called workflow then counts as failed, and GitHub hands on no output of a
# failed called workflow (0.4.0 was signed and then not published that way).
# The sign job succeeds only after the signed files are on the draft release.
#
# Needs gh (GH_TOKEN, with actions: read), GH_REPO and RUN_ID.
set -euo pipefail

[[ -n "${GH_REPO:-}" && -n "${RUN_ID:-}" ]] \
  || { echo "usage: GH_REPO=owner/name RUN_ID=<run> $0" >&2; exit 2; }

# filter=latest: after "Re-run failed jobs" the sign job of an earlier attempt still counts
gh api "repos/$GH_REPO/actions/runs/$RUN_ID/jobs?per_page=100&filter=latest" --jq '
  any(.jobs[]; (.name | test("(^|/ )Sign, manifest and checksums$")) and .status == "completed" and .conclusion == "success")'
