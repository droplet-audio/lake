#!/usr/bin/env bash
# One-time setup for sending the iOS demo app to TestFlight from GitHub
# (.github/workflows/ios-testflight.yml). Run it once on your Mac, from any folder:
#
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/main/scripts/release/setup-testflight.sh)
#   (or, in a clone:  scripts/release/setup-testflight.sh [AuthKey_XXXXXXXXXX.p8] [issuer-id])
#
# Apple makes you click through its website twice; the script opens each page
# and says what to click. What it does:
#
#   1. an App Store Connect API key with the role Admin: you make it on Apple's
#      page and drag the downloaded file in. Admin, because Apple lets only an
#      Admin key sign an app for TestFlight with the certificate Apple keeps
#      (cloud signing), which is what spares you making a certificate.
#   2. it asks Apple, with that key, to register the app's bundle id
#   3. it stores the key in the "testflight" environment on GitHub: only main
#      can use it, and only the workflow's sign job, which compiles nothing
#   4. the app in App Store Connect: Apple has no way to make one but its page
#
# The key is kept in ~/Lake-release-keys/testflight (a folder only you can
# read), because Apple offers the download once. If it leaks, it can do what an
# Admin of your Apple developer account can: revoke it in App Store Connect
# (Users and Access > Integrations) and run this again with a new one.
#
# Safe to run again: it finds the key it saved, checks everything and repairs
# what is missing.
#
#   LAKE_REPO          default droplet-audio/lake
#   LAKE_IOS_BUNDLE_ID default audio.droplet.demo (apps/ios/project.yml)
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
BUNDLE_ID="${LAKE_IOS_BUNDLE_ID:-audio.droplet.demo}"
[[ "$BUNDLE_ID" =~ ^[A-Za-z0-9.-]+$ ]] || { echo "\"$BUNDLE_ID\" is not a bundle id" >&2; exit 2; }
ENVIRONMENT="testflight"             # ios-testflight.yml names it; keep the two in step
DIR="$HOME/Lake-release-keys/testflight"
APPLE="https://api.appstoreconnect.apple.com/v1"

say()  { printf '\n\033[1m%s\033[0m\n' "$*"; }
note() { printf '   %s\n' "$*"; }
die()  { printf '\n\033[31mStopped:\033[0m %s\n' "$*" >&2; exit 1; }
# opens a page in the browser, and prints it in case no browser comes up
show() {
  note "$1"
  if command -v open >/dev/null; then open "$1" >/dev/null 2>&1 || true; fi
}
# a file dragged into Terminal arrives with spaces escaped and sometimes in quotes
dragged() {
  local p
  printf '   > ' >&2
  # without -r: the backslashes Terminal puts before spaces are taken out
  # shellcheck disable=SC2162
  read p || die "no answer. Run this again to carry on."
  p="${p%"${p##*[![:space:]]}"}"
  case "$p" in \'*\') p="${p:1:${#p}-2}" ;; \"*\") p="${p:1:${#p}-2}" ;; esac
  # shellcheck disable=SC2088
  [[ "${p:0:2}" != "~/" ]] || p="$HOME/${p:2}"
  printf '%s' "$p"
}

for tool in gh curl openssl python3; do
  command -v "$tool" >/dev/null || die "\"$tool\" is missing on this Mac. (gh: brew install gh)"
done
gh auth status -h github.com >/dev/null 2>&1 || { say "Sign in to GitHub (a browser window opens)"; gh auth login -h github.com -w; }
[[ "$(gh api "repos/$REPO" --jq .permissions.admin 2>/dev/null)" == "true" ]] \
  || die "gh is not signed in as an admin of $REPO. Nothing was changed."

# ---------- 1. the key ----------
mkdir -p "$DIR"; chmod 700 "$HOME/Lake-release-keys" "$DIR"
p8="${1:-}"
[[ -n "$p8" ]] || p8="$(find "$DIR" -maxdepth 1 -name 'AuthKey_*.p8' | head -1)"
if [[ -z "$p8" ]]; then
  say "1/4 A key for TestFlight (appstoreconnect.apple.com)"
  note "A browser page opens: Users and Access > Integrations > App Store Connect API."
  note "  1. if it says so, click \"Request Access\" and agree (first time only)"
  note "  2. under Team Keys click +, name it \"Lake TestFlight\", choose \"Admin\" under Access,"
  note "     then click Generate"
  note "  3. click Download on its row (Apple offers the file once)"
  note "Then drag the downloaded file (AuthKey_XXXXXXXXXX.p8) into this window and press Return."
  show "https://appstoreconnect.apple.com/access/integrations/api"
  p8="$(dragged)"
fi
[[ -f "$p8" ]] || die "there is no file at \"$p8\". Run this again and drag the .p8 in."
base="$(basename "$p8")"
[[ "$base" =~ ^AuthKey_[A-Z0-9]{10}\.p8$ ]] || die "\"$base\" is not Apple's file name (AuthKey_XXXXXXXXXX.p8). Drag the file as Apple named it."
grep -q "BEGIN PRIVATE KEY" "$p8" || die "that file is not an API key."
[[ "$p8" -ef "$DIR/$base" ]] || { cp "$p8" "$DIR/$base"; chmod 600 "$DIR/$base"; }
p8="$DIR/$base"
key_id="${base#AuthKey_}"; key_id="${key_id%.p8}"

issuer="${2:-}"
issuerfile="$DIR/issuer-id"
# the Issuer ID is the account's, the same for every key: Lake's signing setup may have saved it
[[ -n "$issuer" || -s "$issuerfile" || ! -s "$HOME/Lake-release-keys/apple/issuer-id" ]] \
  || cp "$HOME/Lake-release-keys/apple/issuer-id" "$issuerfile"
if [[ -z "$issuer" && ! -s "$issuerfile" ]]; then
  note "One more thing from that page: the Issuer ID, shown above the list of keys"
  note "(it looks like 69a6de7e-6b7b-47e3-e053-5b8c7c11a4d1). Copy it, paste it here, press Return."
  read -r -p "   > " issuer || die "no answer. Run this again to carry on."
fi
[[ -n "$issuer" ]] || issuer="$(cat "$issuerfile")"
issuer="$(printf '%s' "$issuer" | tr -d '[:space:]' | tr 'A-F' 'a-f')"
[[ "$issuer" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] \
  || die "\"$issuer\" is not an Issuer ID. Run this again and paste the one from the page."
printf '%s' "$issuer" > "$issuerfile"

# ---------- Apple's API, with that key ----------
work="$(mktemp -d "${TMPDIR:-/tmp}/lake-testflight.XXXXXX")"
trap 'rm -rf "$work"' EXIT
# A token Apple accepts for ten minutes: three base64url parts, the last one the
# key's signature of the first two. openssl writes the signature as DER; Apple
# wants the two numbers in it, 32 bytes each.
token() {
  local head claims der
  head="$(printf '{"alg":"ES256","kid":"%s","typ":"JWT"}' "$key_id" | b64url)"
  claims="$(printf '{"iss":"%s","iat":%s,"exp":%s,"aud":"appstoreconnect-v1"}' "$issuer" "$(date +%s)" "$(($(date +%s) + 600))" | b64url)"
  der="$work/signature.der"
  printf '%s.%s' "$head" "$claims" | openssl dgst -sha256 -sign "$p8" -out "$der" || die "openssl could not sign with $base."
  printf '%s.%s.%s' "$head" "$claims" "$(python3 -c '
import sys
d = open(sys.argv[1], "rb").read()
def number(at):
    assert d[at] == 2, "not a signature"
    n = d[at + 2:at + 2 + d[at + 1]].lstrip(b"\0")
    return n.rjust(32, b"\0"), at + 2 + d[at + 1]
at = 3 if d[1] & 0x80 else 2
r, at = number(at)
s, _ = number(at)
sys.stdout.buffer.write(r + s)' "$der" | b64url)"
}
b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
# apple METHOD PATH [json body]: the answer goes to $work/answer, the status is printed
apple() {
  local method="$1" path="$2" body="${3:-}" args=()
  [[ -z "$body" ]] || args=(-H "Content-Type: application/json" -d "$body")
  curl -sS -X "$method" -o "$work/answer" -w '%{http_code}' -H "Authorization: Bearer $(token)" \
    ${args[@]+"${args[@]}"} "$APPLE/$path" || die "could not reach Apple (api.appstoreconnect.apple.com). Nothing was changed on GitHub."
}
field() { python3 -c 'import json,sys; print(eval(sys.argv[2], {"d": json.load(open(sys.argv[1]))}))' "$work/answer" "$1"; }
refused() { python3 -c 'import json,sys
try: print("; ".join(e.get("detail") or e.get("title") or "" for e in json.load(open(sys.argv[1])).get("errors", [])))
except Exception: print("")' "$work/answer"; }

say "2/4 Apple: the key and the app's name for itself ($BUNDLE_ID)"
status="$(apple GET "bundleIds?filter%5Bidentifier%5D=$BUNDLE_ID&limit=200")"
case "$status" in
  200) ;;
  401) die "Apple refused the key (\"$(refused)\"). Is the Issuer ID right ($issuer)? Delete $issuerfile and run this again to enter it afresh, or make a new key if this one was revoked." ;;
  *) die "Apple answered $status to the first question (\"$(refused)\"). Nothing was changed on GitHub." ;;
esac
# the filter also finds longer names that start the same
mine='next((b["attributes"]["seedId"] for b in d["data"] if b["attributes"]["identifier"] == "'"$BUNDLE_ID"'"), "")'
team="$(field "$mine")"
if [[ -z "$team" ]]; then
  status="$(apple POST bundleIds "{\"data\":{\"type\":\"bundleIds\",\"attributes\":{\"identifier\":\"$BUNDLE_ID\",\"name\":\"Droplet demo\",\"platform\":\"IOS\"}}}")"
  case "$status" in
    201) team="$(field 'd["data"]["attributes"]["seedId"]')"; note "registered $BUNDLE_ID" ;;
    403) die "Apple did not let this key register the app's name (\"$(refused)\"). The key needs the role Admin: revoke it on Apple's page, delete $p8, and run this again to make one with Admin." ;;
    *) die "Apple answered $status when registering $BUNDLE_ID (\"$(refused)\"). Nothing was changed on GitHub." ;;
  esac
else
  note "$BUNDLE_ID is registered already"
fi
[[ "$team" =~ ^[A-Z0-9]{10}$ ]] || die "Apple did not say which team the app belongs to (got \"$team\"). Nothing was changed on GitHub."

# ---------- 3. GitHub ----------
say "3/4 GitHub: the \"$ENVIRONMENT\" environment of $REPO"
gh api -X PUT "repos/$REPO/environments/$ENVIRONMENT" \
  -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true' >/dev/null \
  || die "could not create the \"$ENVIRONMENT\" environment on $REPO. Nothing was uploaded."
policies="$(gh api "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" --jq '.branch_policies[] | "\(.type // "branch"):\(.name)"')" \
  || die "could not read the \"$ENVIRONMENT\" environment's rules. Nothing was uploaded."
[[ -z "$policies" || "$policies" == "branch:main" ]] \
  || die "the \"$ENVIRONMENT\" environment lets more than main use it ($(tr '\n' ' ' <<<"$policies")). Remove the others under Settings > Environments > $ENVIRONMENT, then run this again. Nothing was uploaded."
[[ -n "$policies" ]] \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name=main -f type=branch >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to main. Nothing was uploaded."
scope=(-R "$REPO" -e "$ENVIRONMENT")
printf '%s' "$key_id" | gh secret set TESTFLIGHT_API_KEY_ID "${scope[@]}"
printf '%s' "$issuer" | gh secret set TESTFLIGHT_API_ISSUER "${scope[@]}"
printf '%s' "$team" | gh secret set TESTFLIGHT_TEAM_ID "${scope[@]}"
gh secret set TESTFLIGHT_API_KEY_P8 "${scope[@]}" < "$p8"
note "key $key_id stored for team $team; only main can use it"

# ---------- 4. the app in App Store Connect ----------
app_id() {
  [[ "$(apple GET "apps?filter%5BbundleId%5D=$BUNDLE_ID&limit=200")" == 200 ]] || die "Apple answered an error when asked for the app (\"$(refused)\"). GitHub is set up; run this again to finish."
  field 'next((a["id"] for a in d["data"] if a["attributes"]["bundleId"] == "'"$BUNDLE_ID"'"), "")'
}
app="$(app_id)"
if [[ -z "$app" ]]; then
  say "4/4 The app in App Store Connect (Apple offers no other way than its page)"
  note "A browser page opens: Apps. Click the blue + next to \"Apps\", then New App, and fill in:"
  note "  Platforms         iOS"
  note "  Name              Droplet Demo, or any name Apple accepts (it must be unused in the"
  note "                    whole App Store; only you see it, the phone shows \"Droplet\")"
  note "  Primary Language  English (U.S.)"
  note "  Bundle ID         Droplet demo - $BUNDLE_ID (not in the list yet? reload the page)"
  note "  SKU               droplet-demo"
  note "  User Access       Full Access"
  note "Click Create, then come back here and press Return."
  show "https://appstoreconnect.apple.com/apps"
  while [[ -z "$app" ]]; do
    read -r -p "   (Return when the app is created) " _ || die "no answer. GitHub is set up; run this again once the app exists."
    app="$(app_id)"
    [[ -n "$app" ]] || note "Apple does not list an app with the bundle id $BUNDLE_ID yet. Check the Bundle ID you picked."
  done
else
  say "4/4 The app in App Store Connect is there already"
fi

say "Done. One thing is left on Apple's page, so that builds reach your phone:"
note "A browser page opens: the app's TestFlight tab."
note "  1. in the sidebar, click + next to Internal Testing, name the group \"Team\","
note "     leave \"Enable automatic distribution\" ticked, click Create"
note "  2. in the group, click Invite Testers (the + next to Testers), tick yourself, click Add"
note "Then, on the iPhone: install Apple's TestFlight app and sign in with the same Apple account."
note "Each build from Actions > \"iOS demo to TestFlight\" shows up there some minutes after it is sent."
show "https://appstoreconnect.apple.com/apps/$app/testflight/ios"
