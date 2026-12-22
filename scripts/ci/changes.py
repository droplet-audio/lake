#!/usr/bin/env python3
"""Decide which CI jobs a change can affect, so the rest are skipped.

    changes.py --base <commit> [--head <commit>]   (in CI; writes $GITHUB_OUTPUT)
    changes.py --files a/b.rs README.md ...        (to try it)
    changes.py --all                               (everything runs)

Rust crates come from Cargo itself (`cargo metadata`): a changed file belongs
to the crate whose folder holds it, and that crate and every crate that
depends on it are checked. Nothing here lists which crate uses which.

What it prints (and writes to $GITHUB_OUTPUT as name=value):

    rust             any crate is affected (the job then checks the whole
                     workspace: see below)
    cli              the command line `lake` is affected
    ui               the web interface (apps/desktop, not src-tauri)
    release_scripts  the release scripts and what their tests read
    desktop          the installers: the app, its interface, or a script the
                     installer jobs run
    update_e2e       the update test: the app's own code, its interface, or a
                     script the test runs

The Rust job is all or nothing on purpose. `cargo test -p one-crate` builds the
shared dependencies with other features than `--workspace` does (Cargo unifies
features over what is selected), so it would compile them again instead of
taking them from the cache, and take longer than checking everything.

A path no rule knows runs everything, and so does any doubt (no base commit,
Cargo not answering): a job is only skipped when it is known to be untouched.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
JOBS = ("rust", "cli", "ui", "release_scripts", "desktop", "update_e2e")

# Files compiled into a crate from outside its folder (include_str!).
COMPILED_IN = {"models/": ["lake-ml"]}
# Every crate is rebuilt when these change.
ALL_CRATES = ("Cargo.toml", "Cargo.lock", ".cargo/", "rust-toolchain", "rust-toolchain.toml")
# CI itself: everything runs.
EVERYTHING = (".github/workflows/ci.yml", "scripts/ci/")
# What scripts/release/test_release.py and the shell check read.
RELEASE = (
    "scripts/release/", "scripts/install-macos.sh", "CHANGELOG.md", ".github/workflows/",
    "Cargo.toml", "apps/desktop/package.json", "apps/desktop/pnpm-lock.yaml", "apps/desktop/src-tauri/",
)
# The release scripts the installer jobs run (build, collect, sizes, the
# macOS install check, the signing dry run), and those the update test runs.
# The rest of scripts/release (release.sh, the setup scripts, feed-sync.sh,
# the tests) cut and publish a release: only the Release scripts job reads
# them. version.py is tested there too; the installers only ask it for the
# current version. test_changes.py checks these lists against ci.yml.
R = "scripts/release/"
PACKAGING = (
    R + "build.sh", R + "collect.py", R + "sizes.py", R + "e2e-macos.sh", R + "sign.py", R + "feed.py",
    "scripts/install-macos.sh", "models/manifest.toml",
)
UPDATE_TEST = (
    R + "e2e-linux.sh", R + "e2e_server.py", R + "e2e_close.py", R + "build.sh", R + "sign.py", R + "feed.py",
)
# Nothing in CI builds, tests or packages these.
NOTHING = (
    "docs/", "hooks/", "scripts/", "LICENSE", "justfile", "CODEOWNERS", ".github/CODEOWNERS",
    ".github/ISSUE_TEMPLATE/", ".github/PULL_REQUEST_TEMPLATE.md", ".github/dependabot.yml",
    # the iOS demo app: its own build and checks (docs/IOS.md)
    "apps/ios/",
)
APP = "lake-desktop"
CLI = "lake-cli"
APP_DIR = "apps/desktop/"


def under(path: str, prefixes) -> bool:
    return any(path == p or (p.endswith("/") and path.startswith(p)) for p in prefixes)


def workspace(root: Path = ROOT) -> dict[str, dict]:
    """name -> {"dir": "crates/x/", "deps": [names]} for each crate of the workspace."""
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
        cwd=root, check=True, capture_output=True, text=True,
    ).stdout
    meta = json.loads(out)
    top = Path(meta["workspace_root"])
    names = {p["name"] for p in meta["packages"]}
    crates = {}
    for p in meta["packages"]:
        folder = Path(p["manifest_path"]).parent.relative_to(top).as_posix() + "/"
        deps = sorted({d["name"] for d in p["dependencies"] if d.get("path") and d["name"] in names})
        crates[p["name"]] = {"dir": folder, "deps": deps}
    return crates


def dependents(crates: dict[str, dict], changed: set[str]) -> set[str]:
    """The changed crates and every crate that depends on one, directly or not."""
    affected = set(changed)
    grew = True
    while grew:
        grew = False
        for name, c in crates.items():
            if name not in affected and affected.intersection(c["deps"]):
                affected.add(name)
                grew = True
    return affected


def decide(files: list[str], crates: dict[str, dict]) -> tuple[dict[str, bool], set[str], list[str]]:
    """(which jobs run, affected crates, one line per file saying why)."""
    run = dict.fromkeys(JOBS, False)
    touched: set[str] = set()
    why = []
    # the longest folder first: apps/desktop/src-tauri/ before anything above it
    by_dir = sorted(crates.items(), key=lambda kv: -len(kv[1]["dir"]))
    for f in files:
        f = PurePosixPath(f).as_posix()
        reasons = []
        if under(f, EVERYTHING):
            return dict.fromkeys(JOBS, True), set(crates), [f"{f}: CI itself changed, everything runs"]
        if under(f, RELEASE):
            run["release_scripts"] = True
            reasons.append("release scripts")
        if under(f, ALL_CRATES):
            touched.update(crates)
            reasons.append("every crate")
        owner = next((n for n, c in by_dir if f.startswith(c["dir"])), None)
        # words, and what git ignores, are never built
        doc = (f.endswith(".md") and f != "CHANGELOG.md") or PurePosixPath(f).name == ".gitignore"
        if owner and not doc:
            touched.add(owner)
            reasons.append(f"crate {owner}")
        for prefix, users in COMPILED_IN.items():
            if f.startswith(prefix) and not doc:
                touched.update(users)
                reasons.append("compiled into " + ", ".join(users))
        if f.startswith(APP_DIR) and owner != APP and not doc:
            run["ui"] = run["desktop"] = run["update_e2e"] = True
            reasons.append("interface")
        if under(f, PACKAGING):
            run["desktop"] = True
            reasons.append("packaging")
        if under(f, UPDATE_TEST):
            run["update_e2e"] = True
            reasons.append("update test")
        if not reasons:
            if doc or under(f, NOTHING):
                reasons.append("no job")
            else:
                return dict.fromkeys(JOBS, True), set(crates), [f"{f}: no rule knows this path, everything runs"]
        why.append(f"{f}: {', '.join(reasons)}")
    affected = dependents(crates, touched)
    run["rust"] = bool(affected)
    run["cli"] = CLI in affected
    if APP in affected:
        run["desktop"] = True
    # the update test follows the app's own code and the locked dependencies,
    # not every library crate: those are covered by the Rust job and the installers
    if APP in touched:
        run["update_e2e"] = True
    return run, affected, why


def changed_files(base: str, head: str) -> list[str] | None:
    if not base or set(base) == {"0"}:
        return None
    r = subprocess.run(["git", "diff", "--name-only", base, head], cwd=ROOT, capture_output=True, text=True)
    if r.returncode != 0:
        return None
    return [line for line in r.stdout.splitlines() if line]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--base")
    ap.add_argument("--head", default="HEAD")
    ap.add_argument("--files", nargs="*")
    ap.add_argument("--all", action="store_true")
    a = ap.parse_args()

    try:
        crates = workspace()
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError) as e:
        print(f"cargo metadata did not answer ({e}): everything runs", file=sys.stderr)
        crates, a.all = {}, True

    files = None if a.all else a.files if a.files is not None else changed_files(a.base or "", a.head)
    if files is None:
        run, affected, why = dict.fromkeys(JOBS, True), set(crates), ["no list of changed files: everything runs"]
    else:
        run, affected, why = decide(files, crates)

    out = {k: str(v).lower() for k, v in run.items()}
    for k, v in out.items():
        print(f"{k}={v}")
    print("\n".join(why), file=sys.stderr)
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a") as fh:
            fh.writelines(f"{k}={v}\n" for k, v in out.items())
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as fh:
            fh.write("### What this change can affect\n\n| job | runs |\n|---|---|\n")
            fh.writelines(f"| {k} | {'yes' if v else 'skipped'} |\n" for k, v in run.items())
            if run["rust"]:
                fh.write(f"\nCrates this change reaches: {', '.join(sorted(affected)) or 'all'}\n")
            fh.write("\n<details><summary>Why, file by file</summary>\n\n" + "\n".join(f"- {w}" for w in why[:200]) + "\n</details>\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
