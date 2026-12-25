#!/usr/bin/env bash
# Build Lake's installers for one target, the way a release does, WITHOUT the
# release key.
#
#   scripts/release/build.sh --bundles appimage,deb,rpm [--target <triple>] [--updater-off] [-- <cargo args>]
#
# Needs LAKE_UPDATER_PUBKEY (the public half of the release key, compiled into
# Lake as the only key it trusts) and LAKE_UPDATE_URL (the feed).
# --updater-off is for CI: the same packaging, but Lake is built with no key
# and no feed, so that copy never checks for updates.
#
# Tauri only writes the macOS update archive (Lake.app.tar.gz) when it can also
# sign it, so this makes a packaging key that exists for the length of the
# build, lets Tauri sign with it, and deletes the key and its signatures. The
# real signatures are made afterwards by scripts/release/sign.py, in a job that
# builds nothing. A build therefore runs every dependency's build script
# without the release key anywhere near it.
#
# Lake never trusts the packaging key: the key it checks updates against is
# LAKE_UPDATER_PUBKEY, set in code (src-tauri/src/lib.rs), and e2e-linux.sh
# proves a file signed by any other key is refused.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
target=""
bundles=""
updater_off=0
cargo_args=()
while (( $# )); do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    --bundles) bundles="$2"; shift 2 ;;
    --updater-off) updater_off=1; shift ;;
    --) shift; cargo_args=("$@"); break ;;
    *) echo "usage: $0 --bundles <list> [--target <triple>] [--updater-off] [-- <cargo args>]" >&2; exit 2 ;;
  esac
done
[[ -n "$bundles" ]] || { echo "error: --bundles is required" >&2; exit 2; }
if (( updater_off )); then
  unset LAKE_UPDATER_PUBKEY LAKE_UPDATE_URL
else
  [[ -n "${LAKE_UPDATER_PUBKEY:-}" ]] || { echo "error: LAKE_UPDATER_PUBKEY is not set" >&2; exit 1; }
  [[ -n "${LAKE_UPDATE_URL:-}" ]] || { echo "error: LAKE_UPDATE_URL is not set" >&2; exit 1; }
fi
# the release key has no business here; refuse to run next to it
if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]]; then
  echo "error: a signing key is set in this build's environment. Builds do not get the release key; scripts/release/sign.py signs afterwards." >&2
  exit 1
fi

# On Windows this runs in Git Bash, whose own Perl comes first on the path and
# lacks modules that OpenSSL's configure uses. OpenSSL is built from source
# there for the index (docs/VAULT.md), so name a Perl that has them: the first
# on the path that does, or Strawberry Perl where GitHub's machines keep it.
# OPENSSL_SRC_PERL, if already set, is left as it is.
if [[ "${OS:-}" == "Windows_NT" && -z "${OPENSSL_SRC_PERL:-}" ]]; then
  while IFS= read -r perl; do
    if [[ -n "$perl" ]] && "$perl" -MLocale::Maketext::Simple -MIPC::Cmd -e1 >/dev/null 2>&1; then
      OPENSSL_SRC_PERL="$(cygpath -m "$perl")"
      export OPENSSL_SRC_PERL
      break
    fi
  done < <(type -ap perl 2>/dev/null; echo /c/Strawberry/perl/bin/perl.exe)
  [[ -n "${OPENSSL_SRC_PERL:-}" ]] || {
    echo "error: no Perl here can configure OpenSSL (the one that comes with Git for Windows cannot). Install Strawberry Perl, or set OPENSSL_SRC_PERL to a full Perl." >&2
    exit 1
  }
  echo "OpenSSL is configured with $OPENSSL_SRC_PERL"
fi

cd "$ROOT/apps/desktop"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# on Windows (Git Bash) hand native programs a path they can read
if command -v cygpath >/dev/null 2>&1; then tmp="$(cygpath -m "$tmp")"; fi
pnpm -s exec tauri signer generate --ci -p "" -w "$tmp/packaging.key" >/dev/null
packaging_pub="$(tr -d '\r\n' < "$tmp/packaging.key.pub")"
[[ -n "$packaging_pub" ]] || { echo "error: could not make the packaging key" >&2; exit 1; }

updater="\"pubkey\":\"$packaging_pub\""
# only the end-to-end test, which serves its feed from localhost
if [[ "${LAKE_E2E_INSECURE_FEED:-}" == "1" ]]; then
  updater+=",\"dangerousInsecureTransportProtocol\":true"
fi
# a file, not a JSON argument: quotes in arguments do not survive every shell on Windows
printf '%s\n' "{\"bundle\":{\"createUpdaterArtifacts\":true},\"plugins\":{\"updater\":{$updater}}}" > "$tmp/release.conf.json"

args=(build --bundles "$bundles" --config "$tmp/release.conf.json")
[[ -n "$target" ]] && args+=(--target "$target")
(( ${#cargo_args[@]} )) && args+=(-- "${cargo_args[@]}")

TAURI_SIGNING_PRIVATE_KEY="$(cat "$tmp/packaging.key")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
  pnpm -s exec tauri "${args[@]}"

# the packaging signatures mean nothing; none may be mistaken for a release signature
bundle_root="${CARGO_TARGET_DIR:-$ROOT/target}/${target:+$target/}release/bundle"
[[ -d "$bundle_root" ]] || { echo "error: no bundles in $bundle_root" >&2; exit 1; }
find "$bundle_root" -name '*.sig' -type f -delete
echo "built (unsigned for updates) in $bundle_root"
