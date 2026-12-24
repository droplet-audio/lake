#!/usr/bin/env python3
"""Decide whether a failed CI run is started again because GitHub had no machine.

    starved.py --jobs jobs.json --runs runs.json --pulls pulls.json --run <id> --attempt <n>
                                   (in retry-ci.yml; writes $GITHUB_OUTPUT)

GitHub's macOS runners run short some days. A job that waits for one is
offered a machine three times, five minutes apart, and cancelled after 15
minutes: "The job was not acquired by Runner of type hosted even after
multiple attempts". Nothing ran, so nothing is known about the change, and the
run is red all the same.

Such a job has no runner and no steps, which is how it is told from a job that
ran and broke. A run is started again (its failed jobs only) when all of this
holds:

    - at least one job got no machine;
    - no job ran and failed: a red test stays red until it is fixed;
    - the run has been tried fewer than TRIES times: when GitHub has no
      machine for an hour, a person should hear of it;
    - no newer run exists for the same branch: a new push has its own run, and
      starting the old one again would cancel it (ci.yml's concurrency group);
    - a pull request's run still has its pull request open: once it is merged
      or closed nobody waits for the answer, and the jobs would only stand in
      the queue for machines that an open pull request or a release needs.

--jobs is the answer of GET /repos/<repo>/actions/runs/<id>/attempts/<n>/jobs,
--runs that of GET /repos/<repo>/actions/workflows/<workflow>/runs for the
run's branch and event, --pulls that of GET /repos/<repo>/pulls for the open
pull requests of the run's branch. What it prints is the sentence for the run's summary;
$GITHUB_OUTPUT gets retry=true or retry=false.
"""

from __future__ import annotations

import argparse
import json
import os
import sys

# The first try and three more: with one job in two getting a machine on a bad
# day, nine starved jobs in ten are through, an hour after the push at worst.
TRIES = 4
# A job that ends one of these ways did what was asked of it.
FINE = ("success", "skipped", "neutral")


def starved(job: dict) -> bool:
    """Cancelled by GitHub before any machine took it."""
    return (
        job.get("status") == "completed"
        and job.get("conclusion") == "cancelled"
        and not job.get("runner_id")
        and not job.get("steps")
    )


def superseded(runs: list[dict], run_id: int) -> bool:
    """A newer run of the same branch exists (or this one cannot be found
    among the newest, which says the same)."""
    this = next((r for r in runs if r.get("id") == run_id), None)
    if this is None:
        return True

    def repo(r):
        return (r.get("head_repository") or {}).get("full_name")

    return any(
        r.get("run_number", 0) > this.get("run_number", 0)
        and r.get("head_branch") == this.get("head_branch")
        and r.get("event") == this.get("event")
        and repo(r) == repo(this)
        for r in runs
    )


def answered(runs: list[dict], run_id: int, pulls: list[dict] | None) -> bool:
    """The run is a pull request's, and no pull request of its branch is open
    any more. `pulls` is None when nobody asked GitHub."""
    this = next((r for r in runs if r.get("id") == run_id), None)
    return pulls is not None and not pulls and this is not None and this.get("event") == "pull_request"


def decide(
    jobs: list[dict], runs: list[dict], run_id: int, attempt: int, pulls: list[dict] | None = None
) -> tuple[bool, str]:
    """(start it again?, the sentence that says why)."""
    no_machine = sorted(j["name"] for j in jobs if starved(j))
    if not no_machine:
        return False, "Every job that failed had a machine; nothing is started again."
    names = ", ".join(no_machine)
    broken = sorted(
        j["name"] for j in jobs if j.get("status") == "completed" and j.get("conclusion") not in FINE and not starved(j)
    )
    if broken:
        return False, (
            f"GitHub had no machine for: {names}. Not started again, because these ran and did not pass: "
            f"{', '.join(broken)}."
        )
    if attempt >= TRIES:
        return False, (
            f"GitHub had no machine for: {names}, on try {attempt} of {TRIES}. Not started again: "
            "use Re-run failed jobs when macOS runners are back."
        )
    if superseded(runs, run_id):
        return False, f"GitHub had no machine for: {names}. Not started again, because the branch has a newer run."
    if answered(runs, run_id, pulls):
        return False, (
            f"GitHub had no machine for: {names}. Not started again, because the pull request is merged or closed."
        )
    return True, f"GitHub had no machine for: {names}. Starting try {attempt + 1} of {TRIES}."


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--jobs", required=True, help="file: the jobs of this try of the run")
    ap.add_argument("--runs", required=True, help="file: the newest runs of the workflow for this branch and event")
    ap.add_argument("--pulls", help="file: the open pull requests of this branch")
    ap.add_argument("--run", required=True, type=int, help="the run's id")
    ap.add_argument("--attempt", required=True, type=int, help="which try of the run this was")
    args = ap.parse_args()

    with open(args.jobs, encoding="utf-8") as f:
        jobs = json.load(f)["jobs"]
    with open(args.runs, encoding="utf-8") as f:
        runs = json.load(f)["workflow_runs"]
    pulls = None
    if args.pulls:
        with open(args.pulls, encoding="utf-8") as f:
            pulls = json.load(f)
    retry, why = decide(jobs, runs, args.run, args.attempt, pulls)
    print(why)
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a", encoding="utf-8") as f:
            f.write(f"retry={'true' if retry else 'false'}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
