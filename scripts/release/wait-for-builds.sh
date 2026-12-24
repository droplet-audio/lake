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
# is built again by release.yml, up to TRIES times in all, as
# "Build again (...)", then "Build, try 3 (...)" and so on; this waits for
# those too, so the approval already given still counts.
#
# Needs gh (GH_TOKEN, with actions: read), GH_REPO and RUN_ID; TRIES is how
# many tries release.yml gives a build (default 2). Exits 0 when that many
# builds have succeeded, on whichever try. Exits 1 as soon as a build ran and
# did not succeed, got no machine on its last try, or cannot get its next
# try, and after WAIT_MINUTES (default 300: under the 6 hours GitHub gives a
# job, since macOS builds can stand in the queue for more than an hour and a
# timeout here costs a second approval).
set -euo pipefail

want="${1:-}"
tries="${TRIES:-2}"
[[ "$want" =~ ^[1-9][0-9]*$ && "$tries" =~ ^[1-9]$ && -n "${GH_REPO:-}" && -n "${RUN_ID:-}" ]] \
  || { echo "usage: GH_REPO=owner/name RUN_ID=<run> [TRIES=<1-9>] $0 <number of builds>" >&2; exit 2; }
every="${POLL_SECONDS:-30}"
deadline=$((SECONDS + ${WAIT_MINUTES:-300} * 60))

while :; do
  # filter=latest: after "Re-run failed jobs", each job's newest result
  # shellcheck disable=SC2016  # the $names below are jq's
  if state="$(gh api "repos/$GH_REPO/actions/runs/$RUN_ID/jobs?per_page=100&filter=latest" --jq '
      def done: .status == "completed";
      def starved: done and .conclusion == "cancelled" and (.runner_id // 0) == 0 and ((.steps // []) | length) == 0;
      '"$tries"' as $tries
      # every try of every build; a skipped job that still shows "${{" is the
      # unused half of a matrix, not a build
      | [.jobs[]
         | select(.name | test("(^|/ )Build( again|, try [0-9]+)? \\("))
         | select(.name | contains("${{") | not)
         | . + {target: (.name | capture("\\((?<n>.*)\\)$") | .n)}] as $builds
      # the jobs that look for starved builds, by the try they look at
      | [.jobs[]
         | select(.name | test("(^|/ )Which builds got no machine(, after try [0-9]+)?$"))
         | . + {after: ((.name | capture(", after try (?<k>[0-9]+)$") | .k | tonumber) // 1)}] as $lookers
      | [$builds | group_by(.target)[]
         | {target: .[0].target,
            good: any(.[]; done and .conclusion == "success"),
            open: any(.[]; done | not),
            broke: [.[] | select(done and .conclusion != "success" and (starved | not)) | "\(.name): \(.conclusion)"],
            starved: ([.[] | select(starved)] | length)}] as $targets
      | [$targets[]
         | select(.good | not)
         | if (.broke | length) > 0 then .broke[]
           elif .open then empty
           elif .starved >= $tries then "Build (\(.target)): got no machine \(.starved) times"
           else (.starved as $k | $lookers | map(select(.after == $k)) | first) as $looker
             | if $looker != null and ($looker | done and .conclusion != "success")
               then "Build (\(.target)): got no machine and was not started again" else empty end
           end] as $bad
      | ($builds | length),
        ([$targets[] | select(.good)] | length),
        ($bad | join("; ")),
        ([$targets[] | select((.good | not) and .starved > 0) | .target] | join(", "))')"; then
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
    echo "$good of $want builds are done (${total:-0} started)${starved:+; no machine yet for $starved, which is tried again}"
  else
    echo "could not ask GitHub about the builds; trying again"
  fi
  if (( SECONDS >= deadline )); then
    echo "::error::the builds did not finish in ${WAIT_MINUTES:-300} minutes"
    exit 1
  fi
  sleep "$every"
done
