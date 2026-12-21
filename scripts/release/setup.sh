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
#   GitHub secrets  TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD,
#                   only in the "release" environment: only release tags and main
#                   can use it, only after you approve the run, and only the job
#                   that signs (it builds nothing) asks for it
#   GitHub vars     LAKE_UPDATER_PUBKEY, LAKE_UPDATE_URL
#
# The key signs every update. Every Lake ever installed trusts only this key, so:
# if it is lost, installed copies can never update again; if it leaks, someone
# who also controls the feed could push code to every copy. Hence: running this
# again with the same key on this Mac repairs the setup and changes no key, and
# it refuses to make a second key (pass --rotate only if you mean to abandon
# every installed copy).
#
# Settings you can change by setting them before the command:
#   LAKE_REPO          default droplet-audio/lake
#   LAKE_UPDATE_URL    default: the feed on that repository's "feed" release
#   LAKE_UPDATE_CONSENT  on (default), opt-in or ask
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
KEYDIR="$HOME/Lake-release-keys"
ENVIRONMENT="release"   # release.yml and feed.yml name it; keep the three in step
TAURI_CLI="@tauri-apps/cli@2.12.4"   # the version in apps/desktop/pnpm-lock.yaml (test_release.py checks)
ROTATE=0
case "${1:-}" in
  "") ;;
  --rotate) ROTATE=1 ;;
  *) echo "usage: $0 [--rotate]" >&2; exit 2 ;;
esac

# {channel} is filled in by Lake (stable or beta), the {{...}} parts by its updater.
# The default sits in its own variable: inside "${VAR:-...}" the first } would end the default.
default_feed_url="https://github.com/$REPO/releases/download/feed/{channel}.json?v={{current_version}}&os={{target}}&arch={{arch}}&kind={{bundle_type}}"
feed_url="${LAKE_UPDATE_URL:-$default_feed_url}"

say() { printf '\033[1m%s\033[0m\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[[ "$feed_url" == https://* && "$feed_url" == *"{channel}"* ]] \
  || die "LAKE_UPDATE_URL must start with https:// and contain {channel}: $feed_url"
case "${LAKE_UPDATE_CONSENT:-}" in
  ""|on|opt-in|ask) ;;
  *) die "LAKE_UPDATE_CONSENT is on, opt-in or ask, not \"$LAKE_UPDATE_CONSENT\"" ;;
esac

# ---- tools ----
command -v gh >/dev/null || die "GitHub's command line tool is missing. Install it with:  brew install gh   then run this again."
command -v npx >/dev/null || die "Node.js is missing. Install it with:  brew install node   then run this again."
command -v openssl >/dev/null || die "openssl is missing."
gh auth status -h github.com >/dev/null 2>&1 || { say "Sign in to GitHub first:"; gh auth login -h github.com -w; }
gh repo view "$REPO" --json name >/dev/null 2>&1 || die "your GitHub account cannot see $REPO"

# ---- what GitHub holds now. An answer we cannot get stops the script: a
# ---- failed lookup must never read as "there is no key yet" ----
repo_secrets="$(gh secret list -R "$REPO" --json name --jq '.[].name')" \
  || die "could not list $REPO's secrets (you need admin rights on it). Nothing was changed."
if gh api "repos/$REPO/environments/$ENVIRONMENT" >/dev/null 2>&1; then
  env_secrets="$(gh secret list -R "$REPO" -e "$ENVIRONMENT" --json name --jq '.[].name')" \
    || die "could not list the secrets of the \"$ENVIRONMENT\" environment. Nothing was changed."
else
  env_secrets=""
fi
variables="$(gh variable list -R "$REPO" --json name,value --jq '.[] | "\(.name)=\(.value)"')" \
  || die "could not list $REPO's variables. Nothing was changed."
github_pubkey="$(sed -n 's/^LAKE_UPDATER_PUBKEY=//p' <<<"$variables")"
github_has_key=0
grep -qx TAURI_SIGNING_PRIVATE_KEY <<<"$repo_secrets"$'\n'"$env_secrets" && github_has_key=1

# ---- the key: reuse this Mac's, never make a second one by accident ----
mkdir -p "$KEYDIR"
chmod 700 "$KEYDIR"
umask 077
have_local=0
[[ -s "$KEYDIR/lake-updater.key" && -s "$KEYDIR/lake-updater.key.pub" && -s "$KEYDIR/lake-updater.password" ]] && have_local=1

if (( ROTATE )); then
  say "Replacing the updater key (--rotate): copies of Lake installed until now will not update again"
  stamp="$(date +%Y%m%d%H%M%S)"
  for f in lake-updater.key lake-updater.key.pub lake-updater.password; do
    [[ -e "$KEYDIR/$f" ]] && mv "$KEYDIR/$f" "$KEYDIR/$f.replaced-$stamp"
  done
  have_local=0
elif (( have_local )); then
  local_pubkey="$(tr -d '\r\n' < "$KEYDIR/lake-updater.key.pub")"
  if [[ -n "$github_pubkey" && "$github_pubkey" != "$local_pubkey" ]]; then
    die "$REPO is set up with a different updater key than the one in $KEYDIR.
       Installed copies of Lake trust the one on GitHub (LAKE_UPDATER_PUBKEY). Nothing was changed.
       Put that key's three files back in $KEYDIR (from your password manager) and run this again."
  fi
  say "Using the key in $KEYDIR"
elif (( github_has_key )) || [[ -n "$github_pubkey" ]]; then
  die "$REPO already has an updater key, and it is not on this Mac (no key in $KEYDIR).
       Installed copies of Lake trust only that key. Nothing was changed.
       Put its three files back in $KEYDIR (from your password manager) and run this again,
       or, to abandon every installed copy and start over: run with --rotate."
fi

if (( ! have_local )); then
  say "Making the updater signing key"
  password="$(openssl rand -base64 33 | tr -d '\n')"
  npx --yes "$TAURI_CLI" signer generate --ci -p "$password" -w "$KEYDIR/lake-updater.key" >/dev/null
  printf '%s' "$password" > "$KEYDIR/lake-updater.password"
fi
password="$(cat "$KEYDIR/lake-updater.password")"
pubkey="$(tr -d '\r\n' < "$KEYDIR/lake-updater.key.pub")"
[[ -n "$pubkey" ]] || die "the key was not written"

# the key and its password must actually sign before GitHub is told to rely on them
probe="$(mktemp -d)"
trap 'rm -rf "$probe"' EXIT
echo "lake" > "$probe/probe"
TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$password" \
  npx --yes "$TAURI_CLI" signer sign -f "$KEYDIR/lake-updater.key" "$probe/probe" >/dev/null 2>&1 \
  || die "the key in $KEYDIR does not sign with its password file. Nothing was changed on GitHub."
[[ -s "$probe/probe.sig" ]] || die "the key in $KEYDIR produced no signature. Nothing was changed on GitHub."

if [[ "$(uname)" == "Darwin" ]]; then
  security add-generic-password -U -a "$USER" -s "Lake updater signing key" -w "$(cat "$KEYDIR/lake-updater.key")" \
    -j "Signs Lake updates. Losing it means installed copies can never update." >/dev/null
  security add-generic-password -U -a "$USER" -s "Lake updater signing key password" -w "$password" >/dev/null
  if [[ "$(security find-generic-password -a "$USER" -s "Lake updater signing key" -w 2>/dev/null)" == "$(cat "$KEYDIR/lake-updater.key")" ]]; then
    say "Saved a copy in your login Keychain (\"Lake updater signing key\" and \"... password\")"
  else
    say "WARNING: the Keychain copy could not be read back. The only copy is in $KEYDIR; save it in your password manager now."
  fi
fi

# ---- the protected environment that holds the key ----
me="$(gh api user --jq .id)"
gh api -X PUT "repos/$REPO/environments/$ENVIRONMENT" \
  -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true' >/dev/null \
  || die "could not create the \"$ENVIRONMENT\" environment on $REPO (you need admin rights). The key was not uploaded."
# only release tags and main (the feed workflow) may use it
policies="$(gh api "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" --jq '.branch_policies[] | "\(.type // "branch"):\(.name)"')" \
  || die "could not read the \"$ENVIRONMENT\" environment's rules. The key was not uploaded."
grep -qx 'tag:v\*' <<<"$policies" \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name='v*' -f type=tag >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to release tags. The key was not uploaded."
grep -qx 'branch:main' <<<"$policies" \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name=main -f type=branch >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to main. The key was not uploaded."
# you approve each signing run
if gh api -X PUT "repos/$REPO/environments/$ENVIRONMENT" \
  -F 'reviewers[][type]=User' -F "reviewers[][id]=$me" \
  -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true' >/dev/null 2>&1
then
  say "The \"$ENVIRONMENT\" environment: release tags and main only, and each signing run waits for your approval"
else
  say "WARNING: could not make you the approver of the \"$ENVIRONMENT\" environment."
  say "         Add yourself under Settings > Environments > $ENVIRONMENT > Required reviewers."
fi

# ---- GitHub secrets and variables ----
gh secret set TAURI_SIGNING_PRIVATE_KEY -R "$REPO" -e "$ENVIRONMENT" < "$KEYDIR/lake-updater.key"
printf '%s' "$password" | gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD -R "$REPO" -e "$ENVIRONMENT"
# a copy outside the environment would be readable by every workflow job
for name in TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD; do
  if grep -qx "$name" <<<"$repo_secrets"; then
    gh secret delete "$name" -R "$REPO"
    say "Removed the repository-wide copy of $name (it now lives only in the \"$ENVIRONMENT\" environment)"
  fi
done

gh variable set LAKE_UPDATER_PUBKEY -R "$REPO" --body "$pubkey"
gh variable set LAKE_UPDATE_URL -R "$REPO" --body "$feed_url"
if [[ -n "${LAKE_UPDATE_CONSENT:-}" ]]; then
  gh variable set LAKE_UPDATE_CONSENT -R "$REPO" --body "$LAKE_UPDATE_CONSENT"
fi
# no longer used: the workflows name the environment themselves
if grep -q '^LAKE_RELEASE_ENVIRONMENT=' <<<"$variables"; then
  gh variable delete LAKE_RELEASE_ENVIRONMENT -R "$REPO"
fi

cat <<EOF

$(say "Done.")
  Key and password:  $KEYDIR  (and your login Keychain)
  Also save the three files in your password manager now; GitHub cannot give them back.
  Feed URL compiled into Lake:  $feed_url
  Then run scripts/release/setup-cut-release.sh, and release with:  just release patch
EOF
