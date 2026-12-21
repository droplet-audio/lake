#!/usr/bin/env python3
"""Lake's version and release notes, from one place.

The version lives only in the workspace Cargo.toml ([workspace.package]); the
app, the CLI and the updater all read it from there. Release notes live in
CHANGELOG.md under "## Unreleased" until a release moves them under the
version's own heading.

    version.py current            print the version in Cargo.toml
    version.py next patch         print the version a patch, minor or major release would get
    version.py bump 0.3.0         set it, and move the Unreleased notes under 0.3.0
    version.py notes 0.3.0        print the notes of 0.3.0
    version.py check v0.3.0       fail unless the tag, Cargo.toml and CHANGELOG.md agree
"""

from __future__ import annotations

import datetime as dt
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feed import FeedError, norm, parse_version  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
CARGO = ROOT / "Cargo.toml"
CHANGELOG = ROOT / "CHANGELOG.md"
WS_VERSION = re.compile(r'(\[workspace\.package\][^\[]*?\nversion\s*=\s*")([^"]+)(")', re.S)
HEADING = re.compile(r"^## (.+?)\s*$", re.M)


def current() -> str:
    m = WS_VERSION.search(CARGO.read_text())
    if not m:
        raise FeedError("no version in [workspace.package] of Cargo.toml")
    return m.group(2)


def next_version(kind: str) -> str:
    """The version after the current one. A prerelease (0.3.0-beta.1) is followed by its
    own release (0.3.0) for a patch, and for the minor or major it was leading up to."""
    if kind not in ("patch", "minor", "major"):
        raise FeedError(f"a release is a patch, minor or major one, not '{kind}'")
    c = current()
    major, minor, patch = (int(x) for x in c.split("-")[0].split("+")[0].split("."))
    pre = parse_version(c) < parse_version(f"{major}.{minor}.{patch}")
    if kind == "major":
        return f"{major}.0.0" if pre and minor == 0 and patch == 0 else f"{major + 1}.0.0"
    if kind == "minor":
        return f"{major}.{minor}.0" if pre and patch == 0 else f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch}" if pre else f"{major}.{minor}.{patch + 1}"


def sections(text: str) -> list[tuple[str, int, int]]:
    """(heading, start of body, end of body) for every '## ' heading."""
    hs = list(HEADING.finditer(text))
    out = []
    for i, h in enumerate(hs):
        end = hs[i + 1].start() if i + 1 < len(hs) else len(text)
        out.append((h.group(1), h.end(), end))
    return out


def heading_version(h: str) -> str | None:
    first = h.split()[0] if h.split() else ""
    try:
        return norm(first)
    except FeedError:
        return None


def notes(v: str) -> str:
    v = norm(v)
    text = CHANGELOG.read_text()
    for h, start, end in sections(text):
        if heading_version(h) == v:
            return text[start:end].strip()
    raise FeedError(f"CHANGELOG.md has no '## {v}' section")


def bump(v: str, today: str | None = None) -> None:
    v = norm(v)
    old = current()
    if parse_version(v) <= parse_version(old):
        raise FeedError(f"{v} is not newer than {old}")
    text = CHANGELOG.read_text()
    unreleased = next(((s, e) for h, s, e in sections(text) if h.lower() == "unreleased"), None)
    if unreleased is None:
        raise FeedError("CHANGELOG.md has no '## Unreleased' section")
    body = text[unreleased[0]:unreleased[1]].strip()
    if not body:
        raise FeedError("'## Unreleased' in CHANGELOG.md is empty: write what changed first")
    if any(heading_version(h) == v for h, _, _ in sections(text)):
        raise FeedError(f"CHANGELOG.md already has a section for {v}")
    date = today or dt.date.today().isoformat()
    new_text = (
        text[: unreleased[0]].rstrip() + "\n\n"
        + f"## {v} ({date})\n\n{body}\n\n"
        + text[unreleased[1]:].lstrip()
    )
    CHANGELOG.write_text(new_text.rstrip() + "\n")
    CARGO.write_text(WS_VERSION.sub(lambda m: m.group(1) + v + m.group(3), CARGO.read_text(), count=1))


def check(tag: str) -> None:
    if not tag.startswith("v"):
        raise FeedError(f"release tags look like v0.3.0, not '{tag}'")
    v = norm(tag)
    c = current()
    if c != v:
        raise FeedError(f"tag {tag} but Cargo.toml says {c}: tag the commit that the Cut release workflow made")
    if not notes(v):
        raise FeedError(f"the CHANGELOG.md section for {v} is empty")


def main(argv: list[str]) -> int:
    try:
        if argv[:1] == ["current"]:
            print(current())
        elif argv[:1] == ["next"] and len(argv) == 2:
            print(next_version(argv[1]))
        elif argv[:1] == ["bump"] and len(argv) == 2:
            bump(argv[1])
            print(f"{current()} (CHANGELOG.md and Cargo.toml updated)")
        elif argv[:1] == ["notes"] and len(argv) == 2:
            print(notes(argv[1]))
        elif argv[:1] == ["check"] and len(argv) == 2:
            check(argv[1])
            print(f"{argv[1]}: Cargo.toml and CHANGELOG.md agree")
        else:
            print(__doc__, file=sys.stderr)
            return 2
        return 0
    except FeedError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
