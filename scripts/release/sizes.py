#!/usr/bin/env python3
"""Measure what a person downloads and what lands on their disk, from one
platform's bundle folder. CI runs it after every main build, so the numbers in
docs and on the download page come from a real build, never from a guess.

    sizes.py target/release/bundle [--installed-dir DIR] [--summary FILE]

Download sizes are the installer files themselves. Installed size is:

    macOS    the Lake.app folder (what dragging it to Applications copies)
    Linux    the .deb's Installed-Size field; the AppImage is one file and
             stays as downloaded
    Windows  the folder the NSIS installer filled, passed as --installed-dir
             (CI installs silently into it first)

Models are not part of the app: they download on first use, and their sizes
are listed from models/manifest.toml so the table shows the whole footprint.
Prints a Markdown table, appends it to --summary (GITHUB_STEP_SUMMARY), and
prints one ::notice:: line per row so the numbers can be read back through the
GitHub API without downloading the logs.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
INSTALLERS = (".dmg", ".exe", ".msi", ".AppImage", ".deb", ".rpm")


def tree_bytes(path: Path) -> int:
    """Bytes of every regular file under path (symlinks counted once, as links)."""
    if path.is_file():
        return path.stat().st_size
    total = 0
    for dirpath, _dirs, files in os.walk(path):
        for f in files:
            p = Path(dirpath, f)
            if not p.is_symlink():
                total += p.stat().st_size
    return total


def mb(n: int) -> str:
    return f"{n / 1_000_000:,.1f} MB"


def deb_installed(deb: Path) -> int | None:
    try:
        out = subprocess.run(
            ["dpkg-deb", "-f", str(deb), "Installed-Size"],
            check=True, capture_output=True, text=True,
        ).stdout.strip()
        return int(out) * 1024  # the field is in KiB
    except (OSError, subprocess.CalledProcessError, ValueError):
        return None


def rows_for(bundle: Path, installed_dir: Path | None) -> list[tuple[str, str, int]]:
    rows: list[tuple[str, str, int]] = []
    for f in sorted(bundle.rglob("*")):
        if f.is_file() and f.name.endswith(INSTALLERS):
            rows.append(("download", f.name, f.stat().st_size))
            if f.suffix == ".deb":
                n = deb_installed(f)
                if n is not None:
                    rows.append(("installed", f"{f.name} (Installed-Size)", n))
            if f.suffix == ".AppImage":
                rows.append(("installed", f"{f.name} (one file, as downloaded)", f.stat().st_size))
    for app in sorted(bundle.rglob("*.app")):
        if app.is_dir() and app.parent.name == "macos":
            rows.append(("installed", app.name, tree_bytes(app)))
    if installed_dir is not None:
        rows.append(("installed", f"{installed_dir} (NSIS install folder)", tree_bytes(installed_dir)))
    return rows


def model_rows() -> list[tuple[str, str, int]]:
    manifest = tomllib.loads((ROOT / "models" / "manifest.toml").read_text())
    return [("model download", m["id"], int(m["size"])) for m in manifest.get("model", [])]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("bundle", type=Path)
    ap.add_argument("--installed-dir", type=Path)
    ap.add_argument("--summary", type=Path)
    a = ap.parse_args()
    if not a.bundle.is_dir():
        print(f"no bundle folder at {a.bundle}", file=sys.stderr)
        return 1
    rows = rows_for(a.bundle, a.installed_dir) + model_rows()
    lines = ["| What | File | Size |", "| --- | --- | ---: |"]
    lines += [f"| {k} | {name} | {mb(n)} |" for k, name, n in rows]
    table = "\n".join(lines)
    print(table)
    for k, name, n in rows:
        print(f"::notice title=Size::{k}: {name} = {n} bytes ({mb(n)})")
    if a.summary:
        with a.summary.open("a") as fh:
            fh.write("### Lake sizes\n\n" + table + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
