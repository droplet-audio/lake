#!/usr/bin/env python3
"""Sign Lake's installers with the release key, and check the result.

The release key signs every update, and every installed Lake trusts only that
key. So it is used in one place: the `sign` job of release.yml, which runs this
script and nothing it did not get from this repository. The jobs that *build*
the installers run thousands of third-party build scripts; they never see it.

    sign.py sign    --dir dist --version 0.3.0
    sign.py verify  --dir dist --version 0.3.0 --pubkey <LAKE_UPDATER_PUBKEY>

`sign` writes `<installer>.sig` next to every installer the updater can install
(the kinds feed.py knows; a .dmg is not one). Each signature names the version
it was made for, so a feed cannot pass an old build off as a new one. The key
comes from TAURI_SIGNING_PRIVATE_KEY (or _PATH) and
TAURI_SIGNING_PRIVATE_KEY_PASSWORD, as for `tauri signer sign`.

`verify` checks every signature with the `minisign` program (not with the tool
that made it) against the public key compiled into Lake, and that each one is
bound to exactly this version. It fails if an installer has no signature.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import os
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feed import ARTIFACTS, FeedError, norm  # noqa: E402

DEFAULT_SIGN_CMD = "pnpm -s -C apps/desktop exec tauri signer sign"


def installers(folder: Path) -> list[Path]:
    """The files in `folder` that Lake's updater installs, by name."""
    return sorted(p for p in folder.iterdir() if p.is_file() and any(pat.search(p.name) for pat, _ in ARTIFACTS))


def sign(folder: Path, version: str, sign_cmd: str) -> list[Path]:
    version = norm(version)
    found = installers(folder)
    if not found:
        raise FeedError(f"no installers to sign in {folder}")
    for f in found:
        if version not in f.name:
            raise FeedError(f"{f.name} does not carry the version {version} in its name")
    signed = []
    for f in found:
        sig = f.with_name(f.name + ".sig")
        # a signature from anywhere else must not survive as if it were ours
        sig.unlink(missing_ok=True)
        r = subprocess.run(
            shlex.split(sign_cmd) + ["--app-version", version, str(f.resolve())],
            capture_output=True,
            text=True,
        )
        if r.returncode != 0 or not sig.exists():
            # the signer's output can describe the key; show only its last line
            last = (r.stderr.strip() or r.stdout.strip()).splitlines()[-1:] or ["no output"]
            raise FeedError(f"signing {f.name} failed: {last[0]}")
        signed.append(sig)
    return signed


def trusted_fields(sig_text: str) -> dict[str, str]:
    """The `key:value` fields of a minisign signature's trusted comment."""
    for line in sig_text.splitlines():
        if line.startswith("trusted comment: "):
            fields = {}
            for part in line[len("trusted comment: "):].split("\t"):
                k, sep, v = part.partition(":")
                if sep:
                    fields[k] = v
            return fields
    return {}


def verify(folder: Path, version: str, pubkey_b64: str, at_least: int = 1) -> int:
    version = norm(version)
    try:
        pub = base64.b64decode(pubkey_b64.strip(), validate=True)
    except (binascii.Error, ValueError) as e:
        raise FeedError(f"the public key is not base64: {e}") from None
    found = installers(folder)
    missing = [f.name for f in found if not f.with_name(f.name + ".sig").exists()]
    if missing:
        raise FeedError(f"no signature for {', '.join(missing)}")
    orphans = [s.name for s in folder.glob("*.sig") if not s.with_suffix("").exists()]
    if orphans:
        raise FeedError(f"signature without its installer: {', '.join(orphans)}")
    with tempfile.TemporaryDirectory() as d:
        pub_file = Path(d) / "lake.pub"
        pub_file.write_bytes(pub)
        for f in found:
            try:
                raw = base64.b64decode(f.with_name(f.name + ".sig").read_text().strip(), validate=True)
            except (binascii.Error, ValueError):
                raise FeedError(f"{f.name}.sig is not a Tauri signature (base64 of a minisign file)") from None
            sig_file = Path(d) / "check.sig"
            sig_file.write_bytes(raw)
            # minisign checks the file's signature and the trusted comment's own signature
            r = subprocess.run(
                ["minisign", "-Vq", "-p", str(pub_file), "-m", str(f), "-x", str(sig_file)],
                capture_output=True,
                text=True,
            )
            if r.returncode != 0:
                raise FeedError(f"{f.name}: the signature does not match the release key: {r.stderr.strip()}")
            bound = trusted_fields(raw.decode("utf-8", "replace")).get("version")
            if bound != version:
                raise FeedError(f"{f.name}: signed for version {bound or '(none)'}, not {version}")
    if len(found) < at_least:
        raise FeedError(f"expected at least {at_least} signed installers, found {len(found)}")
    return len(found)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("sign", help="sign every installer in a folder")
    v = sub.add_parser("verify", help="check every signature with minisign")
    for p in (s, v):
        p.add_argument("--dir", required=True, type=Path)
        p.add_argument("--version", required=True)
    s.add_argument(
        "--sign-cmd",
        default=os.environ.get("LAKE_SIGN_CMD", DEFAULT_SIGN_CMD),
        help="command that signs a file like `tauri signer sign` (default: the app's Tauri CLI)",
    )
    v.add_argument("--pubkey", required=True, help="the Tauri public key (LAKE_UPDATER_PUBKEY)")
    v.add_argument("--at-least", type=int, default=1, help="fail when fewer installers are signed")
    a = ap.parse_args(argv)
    try:
        if a.cmd == "sign":
            for sig in sign(a.dir, a.version, a.sign_cmd):
                print(f"signed {sig.with_suffix('').name}")
        else:
            n = verify(a.dir, a.version, a.pubkey, a.at_least)
            print(f"{n} signatures match the release key and are bound to {norm(a.version)}")
        return 0
    except FeedError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
