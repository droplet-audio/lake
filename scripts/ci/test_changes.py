#!/usr/bin/env python3
"""Tests of changes.py: which jobs run for which change.

    python3 scripts/ci/test_changes.py        (needs cargo, for the crate graph)
"""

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
        self.assertEqual(jobs("scripts/install-macos.sh"), {"release_scripts", "desktop"})
        self.assertEqual(jobs(".github/workflows/release.yml"), {"release_scripts"})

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


if __name__ == "__main__":
    unittest.main()
