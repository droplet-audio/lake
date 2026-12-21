#!/usr/bin/env python3
"""Gather one platform's installers from target/<triple>/release/bundle into a flat
folder under fixed names.

    collect.py --version 0.3.0 --target aarch64-apple-darwin --out dist

Names (what the download page, sign.py and feed.py rely on):

    Lake_<v>_aarch64.dmg            Lake_<v>_aarch64.app.tar.gz
    Lake_<v>_x64.dmg                Lake_<v>_x64.app.tar.gz
    Lake_<v>_x64-setup.exe
    Lake_<v>_amd64.AppImage
    Lake_<v>_amd64.deb              Lake_<v>_x86_64.rpm

Tauri names some of these after the bundle format's own version rules (an RPM
cannot hold "-beta.1"), so renaming here keeps every name predictable.

No signature is collected: builds are made without the release key
(build.sh), and sign.py signs the collected files afterwards. A .sig found
beside an installer is refused, so a signature from anywhere else can never
ride along into a release.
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

    # (source, new name)
    picks: list[tuple[Path, str]] = []
    if os_name == "macos":
        picks.append((one(bundle / "dmg", "*.dmg"), f"Lake_{v}_{arch}.dmg"))
        picks.append((one(bundle / "macos", "*.app.tar.gz"), f"Lake_{v}_{arch}.app.tar.gz"))
    elif os_name == "windows":
        picks.append((one(bundle / "nsis", "*-setup.exe"), f"Lake_{v}_{arch}-setup.exe"))
    else:
        n = LINUX_NAMES[arch]
        picks.append((one(bundle / "appimage", "*.AppImage"), f"Lake_{v}_{n['appimage']}.AppImage"))
        picks.append((one(bundle / "deb", "*.deb"), f"Lake_{v}_{n['deb']}.deb"))
        picks.append((one(bundle / "rpm", "*.rpm"), f"Lake_{v}_{n['rpm']}.rpm"))

    for src, name in picks:
        stray = src.with_name(src.name + ".sig")
        if stray.exists():
            raise SystemExit(
                f"{stray} exists: builds carry no signatures (build.sh removes the packaging ones); "
                "refusing to collect an installer with a signature of unknown origin"
            )
        shutil.copyfile(src, a.out / name)
        print(f"{name}  <-  {src}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
