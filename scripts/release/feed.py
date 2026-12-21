#!/usr/bin/env python3
"""Lake's update feed: per-version manifests and the stable and beta channels.

Every installed Lake asks one URL for its channel, e.g. ``.../stable.json``. That
file is a Tauri updater manifest (static format) for the version the channel
serves, plus a ``lake`` object for Lake's own rules. This script is the only
thing that writes those files, so every channel move goes through the same
checks. It needs only Python 3.9+; signing a rollback calls ``tauri signer``.

State lives in one folder (on GitHub: the files of the release tagged ``feed``, see feed.yml):

    channels.json         where each channel points, its history, pulled versions
    stable.json           what Lake on the stable channel downloads
    beta.json             what Lake on the beta channel downloads
    release-<v>.json      the manifest of every published version

Commands (``--feed DIR`` everywhere except ``manifest``):

    manifest  build release-<v>.json from a folder of installers and .sig files
    publish   add a version and point beta at it (beta always gets the newest)
    promote   point stable at a version (and beta too, if it is newer)
    pull      stop offering a version: its channels go back to the version before
    rollback  pull, then sign a statement that sends people on it back
    status    print where every channel points
    verify-rollbacks  check every rollback signature with the minisign CLI

Run ``feed.py <command> --help`` for the arguments.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

CHANNELS = ("stable", "beta")
SEMVER = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?"
    r"(?:\+[0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*)?$"
)


class FeedError(Exception):
    """A refused operation; the message says why, for the person running it."""


# ---------- versions ----------


def parse_version(v: str) -> tuple:
    """A sort key that orders versions the way semver (and Lake) does."""
    v = v.strip()
    if v.startswith("v"):
        v = v[1:]
    m = SEMVER.match(v)
    if not m:
        raise FeedError(f"'{v}' is not a version like 0.3.0 or 0.3.0-beta.1")
    major, minor, patch, pre = m.groups()
    core = (int(major), int(minor), int(patch))
    if pre is None:
        return core + ((1,),)  # a release sorts after all of its prereleases
    ids = []
    for part in pre.split("."):
        # numeric identifiers sort before alphanumeric ones
        ids.append((0, int(part), "") if part.isdigit() else (1, 0, part))
    return core + ((0, tuple(ids)),)


def norm(v: str) -> str:
    parse_version(v)
    return v.strip().lstrip("v")


def newer(a: str, b: str | None) -> bool:
    return b is None or parse_version(a) > parse_version(b)


def is_prerelease(v: str) -> bool:
    return "-" in norm(v).split("+")[0]


# ---------- manifest ----------

# (pattern, platform keys). The updater looks for "{os}-{arch}-{bundle}" first,
# then "{os}-{arch}". Linux and Windows list only the bundle-specific key, so a
# .deb install can never be handed an AppImage. macOS lists both, because the
# .app is the only kind there.
ARTIFACTS = [
    (re.compile(r"_universal\.app\.tar\.gz$"),
     ["darwin-aarch64-app", "darwin-x86_64-app", "darwin-aarch64", "darwin-x86_64"]),
    (re.compile(r"_aarch64\.app\.tar\.gz$"), ["darwin-aarch64-app", "darwin-aarch64"]),
    (re.compile(r"_x64\.app\.tar\.gz$"), ["darwin-x86_64-app", "darwin-x86_64"]),
    (re.compile(r"_amd64\.AppImage$"), ["linux-x86_64-appimage"]),
    (re.compile(r"_aarch64\.AppImage$"), ["linux-aarch64-appimage"]),
    (re.compile(r"_amd64\.deb$"), ["linux-x86_64-deb"]),
    (re.compile(r"_arm64\.deb$"), ["linux-aarch64-deb"]),
    (re.compile(r"_x86_64\.rpm$"), ["linux-x86_64-rpm"]),
    (re.compile(r"_aarch64\.rpm$"), ["linux-aarch64-rpm"]),
    (re.compile(r"_x64-setup\.exe$"), ["windows-x86_64-nsis"]),
    (re.compile(r"_arm64-setup\.exe$"), ["windows-aarch64-nsis"]),
    (re.compile(r"_x64_[A-Za-z-]+\.msi$"), ["windows-x86_64-msi"]),
]


def build_manifest(version: str, folder: Path, base_url: str, notes: str, pub_date: str) -> dict:
    """The Tauri static manifest for one version, from the signed installers in ``folder``."""
    version = norm(version)
    platforms: dict[str, dict] = {}
    for sig in sorted(folder.glob("*.sig")):
        artifact = sig.with_suffix("")
        if not artifact.exists():
            raise FeedError(f"{sig.name} has no installer next to it")
        if version not in artifact.name:
            raise FeedError(f"{artifact.name} does not carry the version {version} in its name")
        keys = next((k for pat, k in ARTIFACTS if pat.search(artifact.name)), None)
        if keys is None:
            raise FeedError(f"don't know which platform {artifact.name} is for")
        entry = {
            "url": f"{base_url.rstrip('/')}/{artifact.name}",
            "signature": sig.read_text().strip(),
        }
        for k in keys:
            if k in platforms and platforms[k]["url"] != entry["url"]:
                raise FeedError(f"two installers claim {k}: {platforms[k]['url']} and {entry['url']}")
            platforms[k] = entry
    if not platforms:
        raise FeedError(f"no signed installers (*.sig) in {folder}")
    return {"version": version, "notes": notes.strip(), "pub_date": pub_date, "platforms": platforms}


# ---------- the feed folder ----------


class Feed:
    def __init__(self, root: Path):
        self.root = root
        path = root / "channels.json"
        if path.exists():
            self.state = json.loads(path.read_text())
        else:
            self.state = {}
        self.state.setdefault("pulled", [])
        for c in CHANNELS:
            self.state.setdefault(c, {"current": None, "history": [], "rollback": None})

    # -- reading --

    def release(self, v: str) -> dict:
        p = self.root / f"release-{norm(v)}.json"
        if not p.exists():
            raise FeedError(f"{v} has not been published (no {p.name} in the feed)")
        return json.loads(p.read_text())

    def published(self) -> list[str]:
        out = [p.name[len("release-"):-len(".json")] for p in self.root.glob("release-*.json")]
        return sorted(out, key=parse_version)

    def current(self, channel: str) -> str | None:
        return self.state[channel]["current"]

    # -- moves --

    def _point(self, channel: str, v: str) -> None:
        ch = self.state[channel]
        if ch["current"] == v:
            return
        ch["current"] = v
        ch["history"].append(v)
        # a channel that moves forward needs no rollback: everyone upgrades
        ch["rollback"] = None

    def publish(self, manifest: dict, force: bool = False) -> list[str]:
        v = norm(manifest["version"])
        if v in self.state["pulled"]:
            raise FeedError(f"{v} was pulled; ship a new version number instead")
        target = self.root / f"release-{v}.json"
        if target.exists() and json.loads(target.read_text()) != manifest and not force:
            raise FeedError(f"{v} is already published with different files; ship a new version number")
        target.write_text(json.dumps(manifest, indent=2) + "\n")
        moved = []
        if newer(v, self.current("beta")) or force:
            self._point("beta", v)
            moved.append("beta")
        else:
            print(f"note: beta stays on {self.current('beta')}, which is newer than {v}", file=sys.stderr)
        return moved

    def promote(self, v: str, allow_prerelease: bool = False) -> list[str]:
        v = norm(v)
        self.release(v)
        if v in self.state["pulled"]:
            raise FeedError(f"{v} was pulled and cannot be promoted")
        if is_prerelease(v) and not allow_prerelease:
            raise FeedError(f"{v} is a prerelease; stable gets releases only")
        cur = self.current("stable")
        if cur == v:
            return []  # already there (the command was run twice): nothing to move
        if cur and not newer(v, cur):
            raise FeedError(
                f"stable is on {cur}, which is not older than {v}. Use 'pull' or 'rollback' to go back."
            )
        self._point("stable", v)
        moved = ["stable"]
        if newer(v, self.current("beta")):
            self._point("beta", v)
            moved.append("beta")
        return moved

    def _previous(self, channel: str, bad: str) -> str | None:
        pulled = set(self.state["pulled"]) | {bad}
        for v in reversed(self.state[channel]["history"]):
            if v not in pulled and parse_version(v) < parse_version(bad):
                return v
        return None

    def pull(self, bad: str) -> dict[str, str | None]:
        bad = norm(bad)
        self.release(bad)
        if bad not in self.state["pulled"]:
            self.state["pulled"].append(bad)
        moved = {}
        for c in CHANNELS:
            if self.current(c) != bad:
                continue
            prev = self._previous(c, bad)
            ch = self.state[c]
            ch["current"] = prev
            if prev:
                ch["history"].append(prev)
            # a rollback that sent people to the version now pulled is void
            if (ch.get("rollback") or {}).get("to") == bad:
                ch["rollback"] = None
            moved[c] = prev
        return moved

    def rollback(self, bad: str, signer, days: int, now: dt.datetime) -> dict[str, str | None]:
        bad = norm(bad)
        # A rollback statement can be replayed by whoever controls the feed
        # until it expires, so it never lives long.
        if not 1 <= days <= MAX_ROLLBACK_DAYS:
            raise FeedError(f"a rollback is valid for 1 to {MAX_ROLLBACK_DAYS} days, not {days}")
        before = {c: self.state[c].get("rollback") or {} for c in CHANNELS}
        moved = self.pull(bad)
        if not moved:
            covered = [
                c for c in CHANNELS
                if bad in (self.state[c].get("rollback") or {}).get("from", [])
                and _parse_time(self.state[c]["rollback"]["expires"]) > now
            ]
            if covered:
                return {}  # rolled back already (the command was run twice)
            raise FeedError(f"no channel serves {bad}; nothing to roll back")
        expires = (now + dt.timedelta(days=days)).replace(microsecond=0)
        for c, prev in moved.items():
            if prev is None:
                raise FeedError(
                    f"{c} has no earlier version to go back to; {bad} is pulled but cannot be rolled back"
                )
            old = before[c]
            # Versions an earlier rollback sent away stay covered: when that
            # rollback had the same target, and when its target is the version
            # going bad now (0.3.0 went back to 0.2.4, and now 0.2.4 is bad
            # too: people still on 0.3.0 must not be left there).
            sources = set(old.get("from", [])) if old.get("to") in (prev, bad) else set()
            sources.add(bad)
            sources = {s for s in sources if parse_version(s) > parse_version(prev)}
            st = {
                "channel": c,
                "to": prev,
                "from": sorted(sources),
                "expires": expires.strftime("%Y-%m-%dT%H:%M:%SZ"),
            }
            st["signature"] = signer(statement_message(st))
            self.state[c]["rollback"] = st
        return moved

    # -- writing --

    def render(self) -> None:
        for c in CHANNELS:
            path = self.root / f"{c}.json"
            v = self.current(c)
            if v is None:
                if path.exists():
                    path.unlink()
                continue
            doc = dict(self.release(v))
            doc["lake"] = {"channel": c}
            rb = self.state[c].get("rollback")
            if rb:
                doc["lake"]["rollback"] = rb
            path.write_text(json.dumps(doc, indent=2) + "\n")
        (self.root / "channels.json").write_text(json.dumps(self.state, indent=2) + "\n")

    def status(self) -> str:
        lines = []
        for c in CHANNELS:
            ch = self.state[c]
            line = f"{c:7} {ch['current'] or '(nothing yet)'}"
            if ch.get("rollback"):
                rb = ch["rollback"]
                line += f"   rollback from {', '.join(rb['from'])} until {rb['expires']}"
            lines.append(line)
        if self.state["pulled"]:
            lines.append(f"pulled  {', '.join(sorted(self.state['pulled'], key=parse_version))}")
        pub = self.published()
        lines.append(f"published {', '.join(pub) if pub else '(none)'}")
        return "\n".join(lines)


MAX_ROLLBACK_DAYS = 30


def _parse_time(s: str) -> dt.datetime:
    return dt.datetime.strptime(s, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=dt.timezone.utc)


def statement_message(st: dict) -> str:
    """Must match RollbackStatement::message in apps/desktop/src-tauri/src/updates/rules.rs."""
    return (
        "lake-rollback v1\n"
        f"channel={st['channel']}\n"
        f"to={st['to']}\n"
        f"from={','.join(sorted(st['from']))}\n"
        f"expires={st['expires']}\n"
    )


def tauri_signer(cmd: str):
    """Sign text with ``tauri signer sign`` and return the base64 signature it prints to the .sig file.

    The key comes from TAURI_SIGNING_PRIVATE_KEY (or _PATH) and
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD, exactly as for `tauri build`."""

    def sign(message: str) -> str:
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "rollback.txt"
            f.write_bytes(message.encode())
            r = subprocess.run(shlex.split(cmd) + [str(f)], capture_output=True, text=True)
            sig = f.with_name("rollback.txt.sig")
            if r.returncode != 0 or not sig.exists():
                raise FeedError(f"signing failed: {r.stderr.strip() or r.stdout.strip()}")
            return sig.read_text().strip()

    return sign


def verify_rollbacks(feed: Feed, pubkey_file: Path) -> int:
    """Check each channel's rollback statement with `minisign`, independently of Lake's own code."""
    import base64

    n = 0
    for c in CHANNELS:
        rb = feed.state[c].get("rollback")
        if not rb:
            continue
        with tempfile.TemporaryDirectory() as d:
            msg = Path(d) / "msg"
            sig = Path(d) / "msg.sig"
            msg.write_bytes(statement_message(rb).encode())
            sig.write_bytes(base64.b64decode(rb["signature"]))
            r = subprocess.run(
                ["minisign", "-Vq", "-p", str(pubkey_file), "-m", str(msg), "-x", str(sig)],
                capture_output=True,
                text=True,
            )
            if r.returncode != 0:
                raise FeedError(f"{c}: the rollback signature does not verify: {r.stderr.strip()}")
        n += 1
    return n


# ---------- command line ----------


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    m = sub.add_parser("manifest", help="build release-<v>.json from signed installers")
    m.add_argument("--version", required=True)
    m.add_argument("--dir", required=True, type=Path, help="folder with installers and their .sig files")
    m.add_argument("--base-url", required=True, help="where those files are downloaded from")
    m.add_argument("--notes-file", type=Path, help="release notes (Markdown)")
    m.add_argument("--pub-date", help="RFC 3339; default now")
    m.add_argument("--out", required=True, type=Path)

    for name, hlp in [
        ("publish", "add a version and point beta at it"),
        ("promote", "point stable at a version"),
        ("pull", "stop offering a version"),
        ("rollback", "pull a version and send its users back"),
        ("status", "print the channels"),
        ("verify-rollbacks", "check rollback signatures with minisign"),
    ]:
        p = sub.add_parser(name, help=hlp)
        p.add_argument("--feed", required=True, type=Path)
        if name == "publish":
            p.add_argument("manifest", type=Path, help="a release-<v>.json from 'manifest'")
            p.add_argument("--force", action="store_true", help="point beta at it even if beta is newer")
        elif name == "promote":
            p.add_argument("version")
            p.add_argument("--allow-prerelease", action="store_true")
        elif name in ("pull", "rollback"):
            p.add_argument("version")
        if name == "verify-rollbacks":
            p.add_argument("--pubkey-file", required=True, type=Path, help="a minisign .pub file")
        if name == "rollback":
            p.add_argument("--days", type=int, default=14, help="how long the rollback stays valid (default 14, at most 30)")
            p.add_argument(
                "--sign-cmd",
                default=os.environ.get("LAKE_SIGN_CMD", "pnpm -s -C apps/desktop exec tauri signer sign"),
                help="command that signs a file like `tauri signer sign` (default: the app's Tauri CLI)",
            )

    a = ap.parse_args(argv)
    try:
        if a.cmd == "manifest":
            notes = a.notes_file.read_text() if a.notes_file else ""
            pub = a.pub_date or dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
            doc = build_manifest(a.version, a.dir, a.base_url, notes, pub)
            a.out.write_text(json.dumps(doc, indent=2) + "\n")
            print(f"{a.out}: {doc['version']} for {', '.join(sorted(doc['platforms']))}")
            return 0
        a.feed.mkdir(parents=True, exist_ok=True)
        feed = Feed(a.feed)
        if a.cmd == "verify-rollbacks":
            n = verify_rollbacks(feed, a.pubkey_file)
            print(f"{n} rollback signature(s) verified")
            return 0
        if a.cmd == "publish":
            moved = feed.publish(json.loads(a.manifest.read_text()), a.force)
            print(f"published {norm(json.loads(a.manifest.read_text())['version'])}; moved: {', '.join(moved) or 'nothing'}")
        elif a.cmd == "promote":
            moved = feed.promote(a.version, a.allow_prerelease)
            if moved:
                print(f"{', '.join(moved)} now on {norm(a.version)}")
            else:
                print(f"stable is already on {norm(a.version)}; nothing to do")
        elif a.cmd == "pull":
            moved = feed.pull(a.version)
            for c, v in moved.items():
                print(f"{c} back on {v or '(nothing)'}")
            if not moved:
                print(f"{norm(a.version)} marked pulled; no channel was serving it")
        elif a.cmd == "rollback":
            now = dt.datetime.now(dt.timezone.utc)
            moved = feed.rollback(a.version, tauri_signer(a.sign_cmd), a.days, now)
            for c, v in moved.items():
                print(f"{c} back on {v}; Lake {norm(a.version)} on {c} will go back to it")
            if not moved:
                print(f"{norm(a.version)} is rolled back already; nothing to do")
        if a.cmd != "status":
            feed.render()
        print(feed.status())
        return 0
    except FeedError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
