#!/usr/bin/env bash
# Cut a Lake release: `just release 0.3.0` (or 0.3.0-beta.1).
#
# Sets the version in Cargo.toml, moves the Unreleased notes in CHANGELOG.md
# under it, commits, tags v<version> and pushes. The tag starts
# .github/workflows/release.yml, which builds, signs and uploads a draft
# GitHub release. Nobody gets it until you publish it (docs/RELEASING.md).
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
v="${1:-}"
if [[ -z "$v" ]]; then
  echo "usage: just release <version>   e.g. just release 0.3.0 or 0.3.0-beta.1" >&2
  exit 2
fi
v="${v#v}"

branch="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$branch" != "main" ]]; then
  echo "error: releases are cut from main (you are on $branch)" >&2
  exit 1
fi
if [[ -n "$(git status --porcelain)" ]]; then
  echo "error: commit or stash your changes first" >&2
  git status --short >&2
  exit 1
fi
git fetch -q origin main --tags
if [[ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]]; then
  echo "error: main is not the same as origin/main; pull (or push) first" >&2
  exit 1
fi
if git rev-parse -q --verify "refs/tags/v$v" >/dev/null; then
  echo "error: the tag v$v exists already" >&2
  exit 1
fi

python3 scripts/release/version.py bump "$v"
# Cargo.lock carries the workspace crates' versions too
cargo metadata --format-version 1 >/dev/null
python3 scripts/release/version.py check "v$v" >/dev/null

echo
echo "Release notes for $v:"
python3 scripts/release/version.py notes "$v" | sed 's/^/  /'
echo

git add Cargo.toml Cargo.lock CHANGELOG.md
git commit -q -m "Release $v"
git tag -a "v$v" -m "Lake $v"
git push -q origin main "v$v"

repo="$(git remote get-url origin | sed -E 's#(git@github.com:|https://github.com/)##; s#\.git$##')"
echo "Pushed v$v. The release build runs at https://github.com/$repo/actions/workflows/release.yml"
echo "When it is done, test the draft, then publish it to beta:"
echo "  gh workflow run feed.yml -R $repo -f action=publish -f version=$v"
