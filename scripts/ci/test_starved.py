#!/usr/bin/env python3
"""Tests of starved.py: which failed CI runs are started again.

    python3 scripts/ci/test_starved.py
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import starved  # noqa: E402

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def job(name, conclusion="success", runner=1000002226, steps=16):
    """A job as GitHub's API lists it (the fields starved.py reads)."""
    return {
        "name": name,
        "status": "completed",
        "conclusion": conclusion,
        "runner_id": runner,
        "runner_name": f"GitHub Actions {runner}" if runner else "",
        "steps": [{"name": f"step {i}", "conclusion": conclusion} for i in range(steps)],
    }


def no_machine(name):
    """What lake's run 51248963028 held for "Rust (macos-latest)": cancelled
    by GitHub after 15 minutes, runner_id 0, no steps."""
    return job(name, "cancelled", runner=0, steps=0)


def run(run_id, number, branch="feat/a-branch", event="pull_request", repo="droplet-audio/lake"):
    return {
        "id": run_id,
        "run_number": number,
        "head_branch": branch,
        "event": event,
        "head_repository": {"full_name": repo},
    }


GREEN = [job("Changes"), job("UI"), job("Rust (ubuntu-22.04)"), job("Rust (windows-latest)")]
THIS = [run(7, 220)]


class Decide(unittest.TestCase):
    def test_a_job_that_got_no_machine_is_started_again(self):
        jobs = GREEN + [no_machine("Rust (macos-latest)")]
        retry, why = starved.decide(jobs, THIS, 7, 1)
        self.assertTrue(retry)
        self.assertEqual(why, "GitHub had no machine for: Rust (macos-latest). Starting try 2 of 4.")

    def test_what_waited_on_the_starved_job_does_not_stop_it(self):
        # "Sign and manifest (dry run)" needs the installers: it is skipped when one got no machine
        jobs = GREEN + [
            no_machine("Desktop installers (macos-latest)"),
            no_machine("Rust (macos-latest)"),
            job("Sign and manifest (dry run)", "skipped", runner=0, steps=0),
        ]
        retry, why = starved.decide(jobs, THIS, 7, 1)
        self.assertTrue(retry)
        self.assertIn("Desktop installers (macos-latest), Rust (macos-latest)", why)

    def test_a_test_that_failed_is_left_red(self):
        jobs = [job("Changes"), job("Rust (ubuntu-22.04)", "failure")]
        retry, why = starved.decide(jobs, THIS, 7, 1)
        self.assertFalse(retry)
        self.assertEqual(why, "Every job that failed had a machine; nothing is started again.")

    def test_a_failed_test_beside_a_starved_job_is_left_red(self):
        jobs = [job("Changes"), job("Rust (ubuntu-22.04)", "failure"), no_machine("Rust (macos-latest)")]
        retry, why = starved.decide(jobs, THIS, 7, 1)
        self.assertFalse(retry)
        self.assertIn("these ran and did not pass: Rust (ubuntu-22.04)", why)

    def test_a_job_stopped_while_it_ran_is_not_starved(self):
        # cancelled with a runner and steps: a person or a newer push stopped it, or it timed out
        for conclusion in ("cancelled", "timed_out"):
            jobs = GREEN + [job("Rust (macos-latest)", conclusion, steps=7)]
            self.assertFalse(starved.decide(jobs, THIS, 7, 1)[0], conclusion)
        # a machine took it and it was stopped before its first step
        self.assertFalse(starved.decide(GREEN + [job("Rust (macos-latest)", "cancelled", steps=0)], THIS, 7, 1)[0])

    def test_it_gives_up_after_four_tries(self):
        jobs = GREEN + [no_machine("Rust (macos-latest)")]
        self.assertEqual(starved.TRIES, 4)
        again = [starved.decide(jobs, THIS, 7, n)[0] for n in (1, 2, 3, 4, 5)]
        self.assertEqual(again, [True, True, True, False, False])
        self.assertIn("on try 4 of 4. Not started again", starved.decide(jobs, THIS, 7, 4)[1])

    def test_a_branch_with_a_newer_run_is_left_alone(self):
        # starting the old run again would cancel the new push's run (ci.yml's concurrency group)
        jobs = GREEN + [no_machine("Rust (macos-latest)")]
        retry, why = starved.decide(jobs, [run(9, 221), run(7, 220)], 7, 1)
        self.assertFalse(retry)
        self.assertIn("the branch has a newer run", why)
        # older runs of the branch, and newer runs of other branches, events and forks, do not count
        others = [
            run(7, 220),
            run(5, 219),
            run(9, 221, branch="feat/another"),
            run(10, 222, event="push"),
            run(11, 223, repo="someone/lake"),
        ]
        self.assertTrue(starved.decide(jobs, others, 7, 1)[0])
        # a run that is not among the newest of its branch has newer ones
        self.assertFalse(starved.decide(jobs, [run(9, 221)], 7, 1)[0])


    def test_a_pull_request_that_is_merged_or_closed_is_left_alone(self):
        # lake, 23 December 2026: thirty runs of merged pull requests stood in
        # the queue for Macs while a release waited for one
        jobs = GREEN + [no_machine("Rust (macos-latest)")]
        retry, why = starved.decide(jobs, THIS, 7, 1, pulls=[])
        self.assertFalse(retry)
        self.assertIn("the pull request is merged or closed", why)
        # an open one is waited for, and so is a run nobody asked GitHub about
        self.assertTrue(starved.decide(jobs, THIS, 7, 1, pulls=[{"number": 12, "state": "open"}])[0])
        self.assertTrue(starved.decide(jobs, THIS, 7, 1)[0])
        # main's own runs have no pull request and are still started again
        self.assertTrue(starved.decide(jobs, [run(7, 220, branch="main", event="push")], 7, 1, pulls=[])[0])


class CommandLine(unittest.TestCase):
    def ask(self, jobs, runs=THIS, attempt=1, pulls=None):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "jobs.json").write_text(json.dumps({"total_count": len(jobs), "jobs": jobs}))
            (tmp / "runs.json").write_text(json.dumps({"total_count": len(runs), "workflow_runs": runs}))
            (tmp / "out").write_text("")
            more = []
            if pulls is not None:
                (tmp / "pulls.json").write_text(json.dumps(pulls))
                more = ["--pulls", str(tmp / "pulls.json")]
            done = subprocess.run(
                [sys.executable, str(HERE / "starved.py"), "--jobs", str(tmp / "jobs.json"),
                 "--runs", str(tmp / "runs.json"), "--run", "7", "--attempt", str(attempt), *more],
                env={**os.environ, "GITHUB_OUTPUT": str(tmp / "out")},
                capture_output=True, text=True, check=True,
            )  # fmt: skip
            return (tmp / "out").read_text(), done.stdout

    def test_it_tells_the_workflow(self):
        out, said = self.ask(GREEN + [no_machine("Rust (macos-latest)")])
        self.assertEqual(out, "retry=true\n")
        self.assertEqual(said, "GitHub had no machine for: Rust (macos-latest). Starting try 2 of 4.\n")
        out, _ = self.ask(GREEN + [job("UI", "failure")])
        self.assertEqual(out, "retry=false\n")
        out, said = self.ask(GREEN + [no_machine("Rust (macos-latest)")], pulls=[])
        self.assertEqual(out, "retry=false\n")
        self.assertIn("merged or closed", said)
        out, _ = self.ask(GREEN + [no_machine("Rust (macos-latest)")], pulls=[{"number": 12}])
        self.assertEqual(out, "retry=true\n")


class Workflow(unittest.TestCase):
    """retry-ci.yml cannot run before it is on main; what can be read is checked."""

    text = (ROOT / ".github/workflows/retry-ci.yml").read_text()

    def test_it_follows_the_ci_workflow_by_its_name(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertTrue(ci.startswith("name: CI\n"))
        self.assertIn('workflows: ["CI"]', self.text)

    def test_only_a_failed_run_is_looked_at(self):
        # a run a person or a newer push cancelled ends "cancelled", and its
        # waiting jobs look like starved ones
        self.assertIn("if: github.event.workflow_run.conclusion == 'failure'", self.text)

    def test_it_asks_this_script_and_starts_failed_jobs_only(self):
        self.assertIn("python3 scripts/ci/starved.py", self.text)
        self.assertIn("if: steps.decide.outputs.retry == 'true'", self.text)
        self.assertIn("/rerun-failed-jobs", self.text)

    def test_it_asks_for_the_open_pull_requests_of_the_branch(self):
        self.assertIn('-f head="$HEAD_OWNER:$BRANCH" -f state=open', self.text)
        self.assertIn('--pulls "$RUNNER_TEMP/pulls.json"', self.text)
        self.assertIn("pull-requests: read", self.text)

    def test_ci_runs_these_tests(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("python3 scripts/ci/test_starved.py", ci)


if __name__ == "__main__":
    unittest.main()
