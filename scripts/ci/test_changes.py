#!/usr/bin/env python3
"""Tests of changes.py: which jobs run for which change.

    python3 scripts/ci/test_changes.py        (needs cargo, for the crate graph)
"""

import json
import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import changes  # noqa: E402

CRATES = changes.workspace()


def jobs(*files):
    run, _, _ = changes.decide(list(files), CRATES)
    return {k for k, v in run.items() if v}


ALL = set(changes.JOBS)


class Decide(unittest.TestCase):
    def test_words_run_nothing(self):
        self.assertEqual(jobs("README.md", "CONTRIBUTING.md", "SECURITY.md", ".github/CODEOWNERS"), set())
        self.assertEqual(jobs("docs/RELEASING.md", "LICENSE", ".gitignore", "apps/desktop/.gitignore"), set())
        self.assertEqual(jobs("crates/lake-core/README.md", "apps/desktop/README.md"), set())
        self.assertEqual(jobs("scripts/bench/where-are-my-clips.sh", "hooks/examples/x.sh", "justfile"), set())

    def test_the_changelog_is_read_by_the_release_scripts(self):
        self.assertEqual(jobs("CHANGELOG.md"), {"release_scripts"})

    def test_a_crate_reaches_what_depends_on_it(self):
        # nothing but the command line tool uses lake-cli
        self.assertEqual(jobs("crates/lake-cli/src/main.rs"), {"rust", "cli"})
        # only the app uses lake-device
        self.assertEqual(jobs("crates/lake-device/src/lib.rs"), {"rust", "desktop"})
        # everything uses lake-audio
        self.assertEqual(jobs("crates/lake-audio/src/lib.rs"), {"rust", "cli", "desktop"})

    def test_the_graph_is_cargos(self):
        self.assertEqual(
            changes.dependents(CRATES, {"lake-audio"}),
            {"lake-audio", "lake-core", "lake-ml", "lake-cli", "lake-desktop"},
        )
        self.assertEqual(changes.dependents(CRATES, {"lake-desktop"}), {"lake-desktop"})
        self.assertEqual(CRATES["lake-desktop"]["dir"], "apps/desktop/src-tauri/")

    def test_files_compiled_in_from_outside_a_crate(self):
        self.assertEqual(jobs("models/router/heads.json"), {"rust", "cli", "desktop"})
        self.assertEqual(jobs("models/manifest.toml"), {"rust", "cli", "desktop"})

    def test_the_interface(self):
        self.assertEqual(jobs("apps/desktop/src/App.tsx"), {"ui", "desktop", "update_e2e"})
        self.assertEqual(jobs("apps/desktop/pnpm-lock.yaml"), {"ui", "desktop", "update_e2e", "release_scripts"})

    def test_the_apps_own_code(self):
        self.assertEqual(
            jobs("apps/desktop/src-tauri/src/updates/mod.rs"), {"rust", "desktop", "update_e2e", "release_scripts"}
        )
        self.assertEqual(
            jobs("apps/desktop/src-tauri/tauri.conf.json"), {"rust", "desktop", "update_e2e", "release_scripts"}
        )

    def test_dependencies_reach_every_crate(self):
        self.assertEqual(jobs("Cargo.lock"), {"rust", "cli", "desktop", "update_e2e"})
        self.assertEqual(jobs("Cargo.toml"), {"rust", "cli", "desktop", "update_e2e", "release_scripts"})
        self.assertEqual(jobs(".cargo/config.toml"), {"rust", "cli", "desktop", "update_e2e"})

    def test_release_scripts(self):
        self.assertEqual(jobs("scripts/release/feed.py"), {"release_scripts", "desktop", "update_e2e"})
        self.assertEqual(jobs("scripts/release/build.sh"), {"release_scripts", "desktop", "update_e2e"})
        self.assertEqual(jobs("scripts/release/collect.py"), {"release_scripts", "desktop"})
        self.assertEqual(jobs("scripts/release/e2e-linux.sh"), {"release_scripts", "update_e2e"})
        self.assertEqual(jobs("scripts/install-macos.sh"), {"release_scripts", "desktop"})
        self.assertEqual(jobs(".github/workflows/release.yml"), {"release_scripts"})
        # cutting and publishing a release builds nothing in CI
        for f in ("release.sh", "setup.sh", "setup-cut-release.sh", "feed-sync.sh", "test_release.py", "version.py"):
            self.assertEqual(jobs("scripts/release/" + f), {"release_scripts"}, f)

    def test_a_release_pipeline_change_builds_nothing(self):
        # lake PR 34: workflows, release scripts, docs, the justfile and the changelog
        self.assertEqual(
            jobs(
                ".github/workflows/cut-release.yml", ".github/workflows/feed.yml", ".github/workflows/release.yml",
                ".github/workflows/retry-release.yml", "CHANGELOG.md", "docs/DEVELOPING.md", "docs/RELEASING.md",
                "justfile", "scripts/release/release.sh", "scripts/release/setup-cut-release.sh",
                "scripts/release/setup.sh", "scripts/release/test_release.py", "scripts/release/version.py",
            ),
            {"release_scripts"},
        )

    def test_the_lists_name_every_script_the_jobs_run(self):
        """A script ci.yml's installer or update jobs start must be in the list
        for that job (what those scripts start in turn is listed by hand)."""
        ci = (changes.ROOT / ".github/workflows/ci.yml").read_text()
        blocks = re.split(r"(?m)^(?=  [a-z][a-z0-9-]*:\n)", ci.split("\njobs:\n", 1)[1])
        body = {m.group(1): b for b in blocks if (m := re.match(r"(?:  #.*\n)*  ([a-z0-9-]+):", b))}
        mention = re.compile(r"\b([A-Za-z0-9_-]+\.(?:sh|py))\b")
        here = changes.ROOT / "scripts/release"

        def reach(text):
            return {m for m in mention.findall(text) if (here / m).exists()} - {"version.py"}

        for names, listed in (
            (("desktop", "sign-dry-run"), changes.PACKAGING),
            (("update-e2e",), changes.UPDATE_TEST),
        ):
            used = reach("".join(body[n] for n in names))
            self.assertTrue(used, names)
            missing = {changes.R + u for u in used} - set(listed)
            self.assertEqual(missing, set(), f"{names} run these, so a change to them must run the job")

    def test_ci_itself_and_unknown_paths_run_everything(self):
        self.assertEqual(jobs(".github/workflows/ci.yml"), ALL)
        self.assertEqual(jobs("scripts/ci/changes.py"), ALL)
        self.assertEqual(jobs("README.md", "something/new.txt"), ALL)
        self.assertEqual(jobs("build.gradle"), ALL)

    def test_one_file_that_matters_is_enough(self):
        self.assertEqual(jobs("README.md", "docs/ROUTER.md", "crates/lake-cli/src/main.rs"), {"rust", "cli"})

    def test_no_base_commit_means_no_list(self):
        self.assertIsNone(changes.changed_files("", "HEAD"))
        self.assertIsNone(changes.changed_files("0" * 40, "HEAD"))
        self.assertIsNone(changes.changed_files("not-a-commit", "HEAD"))
        self.assertEqual(changes.changed_files("HEAD", "HEAD"), [])


class MacJobs(unittest.TestCase):
    """macOS runners are short: ci.yml's Mac jobs run only when it is started
    by hand, and a release runs the Mac tests itself before it signs."""

    ci = (changes.ROOT / ".github/workflows/ci.yml").read_text()

    def lists(self):
        """The (by hand, otherwise) halves of every matrix that picks by event."""
        found = re.findall(r"fromJSON\(github\.event_name == 'workflow_dispatch'\s+&& '(.*?)'\s+\|\| '(.*?)'\) \}\}", self.ci, re.S)
        return [(json.loads(hand), json.loads(other)) for hand, other in found]

    def test_a_pull_request_or_a_push_starts_no_mac_job(self):
        self.assertIn("\n  workflow_dispatch:\n", self.ci)
        lists = self.lists()
        self.assertEqual(len(lists), 2, "the Rust jobs and the installers")
        for hand, other in lists:
            self.assertIn("macos", json.dumps(hand))
            self.assertNotIn("macos", json.dumps(other))
            self.assertIn("ubuntu-22.04", json.dumps(other))
            self.assertIn("windows-latest", json.dumps(other))
        # no job names a Mac runner any other way
        rest = re.sub(r"fromJSON\(.*?\) \}\}", "", self.ci, flags=re.S)
        self.assertNotRegex(rest, r"(?m)^\s*(runs-on|os|- os):.*macos")

    def test_the_dry_run_does_not_wait_for_a_mac_archive(self):
        self.assertIn("--at-least 4 --manifest", self.ci)
        dry = self.ci[self.ci.index("\n  sign-dry-run:\n"):]
        self.assertIn("if: github.event_name != 'workflow_dispatch'", dry)

    def test_a_release_runs_the_mac_tests_before_it_builds_or_reads_a_secret(self):
        release = (changes.ROOT / ".github/workflows/release.yml").read_text()
        mac = release[release.index("\n  build-mac:\n"):release.index("\n  starved:\n")]
        test = mac.index("run: cargo test --workspace")
        self.assertLess(test, mac.index("secrets.APPLE_CERTIFICATE"))
        self.assertLess(test, mac.index("scripts/release/build.sh"))
        # the second try of a starved build runs the same steps, so the tests too
        self.assertIn("    steps: &mac_steps\n", mac)
        self.assertIn("    steps: *mac_steps", release)


if __name__ == "__main__":
    unittest.main()
