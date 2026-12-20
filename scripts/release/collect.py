#!/usr/bin/env python3
"""Gather one platform's installers from target/<triple>/release/bundle into a flat
folder under fixed names, each next to its updater signature where it has one.

    collect.py --version 0.3.0 --target aarch64-apple-darwin --out dist

Names (what the download page and feed.py rely on):

    Lake_<v>_aarch64.dmg            Lake_<v>_aarch64.app.tar.gz (+ .sig)
    Lake_<v>_x64.dmg                Lake_<v>_x64.app.tar.gz (+ .sig)
    Lake_<v>_x64-setup.exe (+ .sig)
    Lake_<v>_amd64.AppImage (+ .sig)
    Lake_<v>_amd64.deb (+ .sig)     Lake_<v>_x86_64.rpm (+ .sig)

Tauri names some of these after the bundle format's own version rules (an RPM
cannot hold "-beta.1"), so renaming here keeps every name predictable. The
signature covers the file's bytes, not its name.
"""

from __future__ import annotations

import argparse
import shutil
import sys
from pathlib import Path

ARCH = {
    "aarch64-apple-darwin": ("macos", "aarch64"),
    "x86_64-apple-darwin": ("macos", "x64"),
    "x86_64-pc-windows-msvc": ("windows", "x64"),
    "aarch64-pc-windows-msvc": ("windows", "arm64"),
    "x86_64-unknown-linux-gnu": ("linux", "x86_64"),
    "aarch64-unknown-linux-gnu": ("linux", "aarch64"),
}

LINUX_NAMES = {
    "x86_64": {"appimage": "amd64", "deb": "amd64", "rpm": "x86_64"},
    "aarch64": {"appimage": "aarch64", "deb": "arm64", "rpm": "aarch64"},
}


def one(folder: Path, pattern: str) -> Path:
    found = sorted(folder.glob(pattern)) if folder.exists() else []
    if len(found) != 1:
        raise SystemExit(f"expected one {pattern} in {folder}, found {[f.name for f in found]}")
    return found[0]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--version", required=True)
    ap.add_argument("--target", required=True, choices=sorted(ARCH))
    ap.add_argument("--root", type=Path, default=Path("target"), help="cargo target dir (default: target)")
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()

    os_name, arch = ARCH[a.target]
    bundle = a.root / a.target / "release" / "bundle"
    v = a.version.lstrip("v")
    a.out.mkdir(parents=True, exist_ok=True)

    # (source, new name, signed?)
    picks: list[tuple[Path, str, bool]] = []
    if os_name == "macos":
        picks.append((one(bundle / "dmg", "*.dmg"), f"Lake_{v}_{arch}.dmg", False))
        picks.append((one(bundle / "macos", "*.app.tar.gz"), f"Lake_{v}_{arch}.app.tar.gz", True))
    elif os_name == "windows":
        picks.append((one(bundle / "nsis", "*-setup.exe"), f"Lake_{v}_{arch}-setup.exe", True))
    else:
        n = LINUX_NAMES[arch]
        picks.append((one(bundle / "appimage", "*.AppImage"), f"Lake_{v}_{n['appimage']}.AppImage", True))
        picks.append((one(bundle / "deb", "*.deb"), f"Lake_{v}_{n['deb']}.deb", True))
        picks.append((one(bundle / "rpm", "*.rpm"), f"Lake_{v}_{n['rpm']}.rpm", True))

    for src, name, signed in picks:
        shutil.copyfile(src, a.out / name)
        print(f"{name}  <-  {src}")
        if signed:
            sig = src.with_name(src.name + ".sig")
            if not sig.exists():
                raise SystemExit(f"{sig} is missing: was the build run with createUpdaterArtifacts and a signing key?")
            shutil.copyfile(sig, a.out / (name + ".sig"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
