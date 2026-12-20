#!/usr/bin/env bash
# One-time setup for Lake releases. Run it once, from any folder, on your Mac:
#
#   bash <(gh api -H "Accept: application/vnd.github.raw" "repos/droplet-audio/lake/contents/scripts/release/setup.sh")
#   (or, in a clone:  scripts/release/setup.sh)
#
# It makes the updater signing key, keeps two copies of it on this Mac, and gives
# GitHub what release.yml and feed.yml need. It never prints the private key.
#
#   key + password  ~/Lake-release-keys/ (folder only you can read) and the login Keychain
#   GitHub secrets  TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD
#   GitHub vars     LAKE_UPDATER_PUBKEY, LAKE_UPDATE_URL, LAKE_RELEASE_ENVIRONMENT
#
# The key signs every update. Every Lake ever installed trusts only this key, so:
# if it is lost, installed copies can never update again; if it leaks, someone
# who also controls the feed could push code to every copy. Hence the refusal to
# run twice (pass --rotate only if you mean to abandon every installed copy).
#
# Settings you can change by setting them before the command:
#   LAKE_REPO          default droplet-audio/lake
#   LAKE_UPDATE_URL    default: the feed on that repository's "feed" release
#   LAKE_UPDATE_CONSENT  opt-in (default) or ask
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
KEYDIR="$HOME/Lake-release-keys"
ROTATE=0
[[ "${1:-}" == "--rotate" ]] && ROTATE=1

say() { printf '\033[1m%s\033[0m\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

# ---- tools ----
command -v gh >/dev/null || die "GitHub's command line tool is missing. Install it with:  brew install gh   then run this again."
command -v npx >/dev/null || die "Node.js is missing. Install it with:  brew install node   then run this again."
command -v openssl >/dev/null || die "openssl is missing."
gh auth status -h github.com >/dev/null 2>&1 || { say "Sign in to GitHub first:"; gh auth login -h github.com -w; }
gh repo view "$REPO" --json name >/dev/null 2>&1 || die "your GitHub account cannot see $REPO"

# ---- never replace a key by accident ----
existing_secret() { gh secret list -R "$REPO" ${1:+-e "$1"} 2>/dev/null | grep -q '^TAURI_SIGNING_PRIVATE_KEY\b'; }
if (existing_secret "" || existing_secret release) && (( ! ROTATE )); then
  die "$REPO already has an updater key. Installed copies of Lake trust only that one; nothing to do.
       (To replace it anyway and abandon every installed copy: run with --rotate.)"
fi
mkdir -p "$KEYDIR"
chmod 700 "$KEYDIR"
umask 077
if [[ -s "$KEYDIR/lake-updater.key" && -s "$KEYDIR/lake-updater.password" ]] && (( ! ROTATE )); then
  # an earlier run made the key but stopped before GitHub had it: use that key
  say "Using the key an earlier run made in $KEYDIR"
  password="$(cat "$KEYDIR/lake-updater.password")"
else
  say "Making the updater signing key"
  if (( ROTATE )); then
    stamp="$(date +%Y%m%d%H%M%S)"
    for f in lake-updater.key lake-updater.key.pub lake-updater.password; do
      [[ -e "$KEYDIR/$f" ]] && mv "$KEYDIR/$f" "$KEYDIR/$f.replaced-$stamp"
    done
  fi
  password="$(openssl rand -base64 33 | tr -d '\n')"
  npx --yes @tauri-apps/cli@2 signer generate --ci -p "$password" -w "$KEYDIR/lake-updater.key" >/dev/null
  printf '%s' "$password" > "$KEYDIR/lake-updater.password"
fi
pubkey="$(tr -d '\n' < "$KEYDIR/lake-updater.key.pub")"
[[ -n "$pubkey" ]] || die "the key was not written"

if [[ "$(uname)" == "Darwin" ]]; then
  security add-generic-password -U -a "$USER" -s "Lake updater signing key" -w "$(cat "$KEYDIR/lake-updater.key")" \
    -j "Signs Lake updates. Losing it means installed copies can never update." >/dev/null
  security add-generic-password -U -a "$USER" -s "Lake updater signing key password" -w "$password" >/dev/null
  say "Saved a copy in your login Keychain (\"Lake updater signing key\" and \"... password\")"
fi

# ---- a protected place for the secrets, where the plan allows it ----
env_name=""
me="$(gh api user --jq .id)"
if gh api -X PUT "repos/$REPO/environments/release" --input - >/dev/null 2>&1 <<JSON
{ "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true } }
JSON
then
  env_name="release"
  # only release tags and main (the feed workflow) may use it
  gh api -X POST "repos/$REPO/environments/release/deployment-branch-policies" -f name='v*' -f type=tag >/dev/null 2>&1 || true
  gh api -X POST "repos/$REPO/environments/release/deployment-branch-policies" -f name=main -f type=branch >/dev/null 2>&1 || true
  # you approve each release build (needs a paid plan on private repositories; skipped quietly otherwise)
  gh api -X PUT "repos/$REPO/environments/release" --input - >/dev/null 2>&1 <<JSON || true
{ "reviewers": [ { "type": "User", "id": $me } ],
  "deployment_branch_policy": { "protected_branches": false, "custom_branch_policies": true } }
JSON
  say "Secrets go in the protected \"release\" environment (only release tags and main can read them)"
else
  say "This repository's plan has no protected environments; secrets go in the repository's Actions secrets"
fi

# ---- GitHub secrets and variables ----
scope=(-R "$REPO")
[[ -n "$env_name" ]] && scope+=(-e "$env_name")
gh secret set TAURI_SIGNING_PRIVATE_KEY "${scope[@]}" < "$KEYDIR/lake-updater.key"
printf '%s' "$password" | gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD "${scope[@]}"

feed_url="${LAKE_UPDATE_URL:-https://github.com/$REPO/releases/download/feed/{channel}.json?v={{current_version}}&os={{target}}&arch={{arch}}&kind={{bundle_type}}}"
gh variable set LAKE_UPDATER_PUBKEY -R "$REPO" --body "$pubkey"
gh variable set LAKE_UPDATE_URL -R "$REPO" --body "$feed_url"
gh variable set LAKE_RELEASE_ENVIRONMENT -R "$REPO" --body "$env_name"
if [[ -n "${LAKE_UPDATE_CONSENT:-}" ]]; then
  gh variable set LAKE_UPDATE_CONSENT -R "$REPO" --body "$LAKE_UPDATE_CONSENT"
fi

cat <<EOF

$(say "Done.")
  Key and password:  $KEYDIR  (and your login Keychain)
  Also save both in your password manager now; GitHub cannot give them back.
  Feed URL compiled into Lake:  $feed_url
  First release:  in a clone of $REPO on main, run   just release 0.1.0
EOF
