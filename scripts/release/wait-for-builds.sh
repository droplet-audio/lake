#!/usr/bin/env bash
# Wait until this run's release builds are done. Used by release.yml's sign job.
#
# The sign job holds the updater key, so GitHub asks for an approval before it
# starts. It does not list the builds under `needs`: it starts as soon as it is
# approved, which can be while they are still running, and waits for them here.
# So the approval can be given at the start of a release, not 20 minutes in.
#
#   wait-for-builds.sh <number of builds>
#
# A build that got no machine (cancelled by GitHub with no runner and no steps)
# is built once more by release.yml, as "Build again (...)"; this waits for
# that too, so the approval already given still counts.
#
# Needs gh (GH_TOKEN, with actions: read), GH_REPO and RUN_ID. Exits 0 when
# that many builds have succeeded, first or second try. Exits 1 as soon as a
# build ran and did not succeed, a second try did not succeed, or a starved
# build cannot get its second try, and after WAIT_MINUTES (default 300: under the 6 hours GitHub gives a job, since macOS builds can stand in the queue for more than an hour and a timeout here costs a second approval).
set -euo pipefail

want="${1:-}"
[[ "$want" =~ ^[1-9][0-9]*$ && -n "${GH_REPO:-}" && -n "${RUN_ID:-}" ]] \
  || { echo "usage: GH_REPO=owner/name RUN_ID=<run> $0 <number of builds>" >&2; exit 2; }
every="${POLL_SECONDS:-30}"
deadline=$((SECONDS + ${WAIT_MINUTES:-300} * 60))

while :; do
  # filter=latest: after "Re-run failed jobs", each job's newest result
  # shellcheck disable=SC2016  # the $names below are jq's
  if state="$(gh api "repos/$GH_REPO/actions/runs/$RUN_ID/jobs?per_page=100&filter=latest" --jq '
      def done: .status == "completed";
      def starved: done and .conclusion == "cancelled" and (.runner_id // 0) == 0 and ((.steps // []) | length) == 0;
      def said: "\(.name): \(.conclusion)";
      [.jobs[] | select(.name | test("(^|/ )Build \\("))] as $first
      | [.jobs[] | select(.name | test("(^|/ )Build again \\("))] as $again
      | ([.jobs[] | select(.name | test("(^|/ )Which builds got no machine$"))] | first) as $lister
      | [$first[] | select(starved)] as $starved
      # a skipped second try is the unused half of the matrix, not a build
      | ([$first[] | select(done and .conclusion != "success" and (starved | not)) | said]
         + [$again[] | select(done and .conclusion != "success" and .conclusion != "skipped") | said]
         + (if ($starved | length) > 0 and $lister != null and ($lister | done and .conclusion != "success")
            then [$starved[] | "\(.name): got no machine and was not started again"] else [] end)) as $bad
      | [($first | length),
         ([$first[], $again[] | select(done and .conclusion == "success")] | length),
         ($bad | join("; ")),
         ([$starved[] | .name] | join(", "))]
      | .[]')"; then
    mapfile -t f <<<"$state"
    total="${f[0]:-0}" good="${f[1]:-0}" bad="${f[2]:-}" starved="${f[3]:-}"
    if [[ -n "$bad" ]]; then
      echo "::error::a build did not succeed, so nothing is signed ($bad)"
      exit 1
    fi
    if (( good >= want )); then
      echo "All $good builds succeeded."
      exit 0
    fi
    echo "$good of $want builds are done (${total:-0} started)${starved:+; no machine yet for $starved, which gets one more try}"
  else
    echo "could not ask GitHub about the builds; trying again"
  fi
  if (( SECONDS >= deadline )); then
    echo "::error::the builds did not finish in ${WAIT_MINUTES:-300} minutes"
    exit 1
  fi
  sleep "$every"
done
