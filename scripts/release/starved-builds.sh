#!/usr/bin/env bash
# Which of a release's builds got no machine. Used by release.yml's "starved" job.
#
# macOS runners run short some days: GitHub cancels a job that has waited 15
# minutes for one. Such a job has no runner and no steps, which is how it is
# told from a build that ran and broke, or one a person cancelled mid-way.
#
#   starved-builds.sh '<the build matrix, a JSON list of {"name": ...}>'
#
# Prints the entries of that list whose first try, the job "Build (<name>)" of
# this run, ended that way, as one line of JSON ("[]" when there is none).
# release.yml builds exactly those once more. Needs gh (GH_TOKEN, with
# actions: read), GH_REPO and RUN_ID.
set -euo pipefail

matrix="${1:-}"
[[ -n "$matrix" && -n "${GH_REPO:-}" && -n "${RUN_ID:-}" ]] \
  || { echo "usage: GH_REPO=owner/name RUN_ID=<run> $0 '<matrix json>'" >&2; exit 2; }

names="$(gh api "repos/$GH_REPO/actions/runs/$RUN_ID/jobs?per_page=100&filter=latest" --jq '
  [.jobs[]
   | select(.conclusion == "cancelled" and (.runner_id // 0) == 0 and ((.steps // []) | length) == 0)
   | (.name | capture("(^|/ )Build \\((?<n>.*)\\)$") | .n)]')"
jq -c --argjson names "$names" '[.[] | select(.name as $n | $names | index($n))]' <<<"$matrix"
