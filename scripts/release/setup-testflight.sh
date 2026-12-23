#!/usr/bin/env bash
# One-time setup for sending the iOS demo app to TestFlight from GitHub
# (.github/workflows/ios-testflight.yml). Run it once on your Mac, from any folder:
#
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/main/scripts/release/setup-testflight.sh)
#   (or, in a clone:  scripts/release/setup-testflight.sh)
#
# Apple makes you click through its website; the script opens each page, says
# what to click and checks what comes back. What ends up where:
#
#   1. an "Apple Distribution" certificate. Its private key is made here and
#      leaves this Mac only for GitHub, packed with the certificate.
#   2. the app's name for itself at Apple (its bundle id)
#   3. a provisioning profile: Apple's statement that this certificate may
#      sign this one app for the App Store and TestFlight
#   4. an App Store Connect API key with the role Developer, the lowest that
#      may upload a build. Lake's notarization key is one already and is used
#      if it is on this Mac; Apple has no key that is limited to one app.
#   5. all of it in the "testflight" environment on GitHub: only main can use
#      it, and only the workflow's sign job, which compiles nothing
#   6. the app in App Store Connect, which only Apple's page can make
#
# What each could do if it leaked from GitHub:
#   the certificate   sign an iPhone app as your team. Such an app installs
#                     nowhere until Apple takes it as an upload, which needs
#                     the key below too. Revoke it at developer.apple.com >
#                     Certificates; builds already in TestFlight keep working.
#   the profile       nothing by itself: it is a signed note, not a secret
#   the API key       what a Developer of your Apple account may: upload builds
#                     of any of your apps, see your apps and their TestFlight
#                     builds, have Apple notarize Mac software. It cannot manage
#                     users, sign agreements, change prices, make an app, submit
#                     one to the App Store or make distribution certificates.
#                     Revoke it in App Store Connect > Users and Access >
#                     Integrations.
#   both together     upload a build of this app that your internal testers
#                     (you) are offered in TestFlight. Nothing reaches the App
#                     Store or outside testers that way.
#
# Everything is kept in ~/Lake-release-keys/testflight (a folder only you can
# read). Safe to run again: it carries on where it stopped, checks everything
# and repairs what is missing on GitHub.
#
# Written for the bash that ships with macOS (3.2).
#
#   LAKE_REPO          default droplet-audio/lake
#   LAKE_IOS_BUNDLE_ID default audio.droplet.demo (apps/ios/project.yml)
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
BUNDLE_ID="${LAKE_IOS_BUNDLE_ID:-audio.droplet.demo}"
[[ "$BUNDLE_ID" =~ ^[A-Za-z0-9.-]+$ ]] || { echo "\"$BUNDLE_ID\" is not a bundle id" >&2; exit 2; }
ENVIRONMENT="testflight"             # ios-testflight.yml names it; keep the two in step
DIR="$HOME/Lake-release-keys/testflight"
LAKE_KEYS="$HOME/Lake-release-keys/apple"   # where Lake's signing setup keeps the notarization key
APPLE="https://api.appstoreconnect.apple.com/v1"
OPENSSL=/usr/bin/openssl   # macOS's own: the .p12 it writes is the kind macOS's keychain reads

say()  { printf '\n\033[1m%s\033[0m\n' "$*"; }
note() { printf '   %s\n' "$*"; }
die()  { printf '\n\033[31mStopped:\033[0m %s\n' "$*" >&2; exit 1; }
# opens a page in the browser, and prints it in case no browser comes up
show() {
  note "$1"
  if command -v open >/dev/null; then open "$1" >/dev/null 2>&1 || true; fi
}
reveal() { if command -v open >/dev/null; then open -R "$1" >/dev/null 2>&1 || true; fi; }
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
cn() { "$OPENSSL" x509 -in "$1" -noout -subject -nameopt multiline,utf8 | sed -n 's/^ *commonName *= *//p' | head -1; }

[[ -x "$OPENSSL" ]] || die "openssl is missing at $OPENSSL."
for tool in gh curl python3; do
  command -v "$tool" >/dev/null || die "\"$tool\" is missing on this Mac. (gh: brew install gh)"
done
gh auth status -h github.com >/dev/null 2>&1 || { say "Sign in to GitHub (a browser window opens)"; gh auth login -h github.com -w; }
[[ "$(gh api "repos/$REPO" --jq .permissions.admin 2>/dev/null)" == "true" ]] \
  || die "gh is not signed in as an admin of $REPO. Nothing was changed."

mkdir -p "$DIR"; chmod 700 "$HOME/Lake-release-keys" "$DIR"
umask 077
key="$DIR/distribution.key"
csr="$DIR/Lake-TestFlight.certSigningRequest"
pem="$DIR/distribution.pem"
profile="$DIR/testflight.mobileprovision"
work="$(mktemp -d "${TMPDIR:-/tmp}/lake-testflight.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# ---------- 1. the certificate ----------
if [[ ! -s "$key" ]]; then
  say "1/6 Making the certificate's private key"
  "$OPENSSL" genrsa -out "$key" 2048 2>/dev/null || die "could not make the key."
fi
[[ -s "$csr" ]] || "$OPENSSL" req -new -key "$key" -out "$csr" -subj "/CN=Lake TestFlight" 2>/dev/null || die "could not make the request file."
print_of_key="$("$OPENSSL" rsa -in "$key" -noout -modulus 2>/dev/null | "$OPENSSL" sha256)"
if [[ ! -s "$pem" ]]; then
  say "1/6 The certificate (developer.apple.com)"
  note "A browser page and a Finder window open. On the page:"
  note "  1. choose \"Apple Distribution\" (under Software), Continue"
  note "  2. Choose File: pick Lake-TestFlight.certSigningRequest (drag it from the Finder window"
  note "     onto the button), Continue"
  note "  3. Download"
  note "Then drag the downloaded file (distribution.cer) into this window and press Return."
  show "https://developer.apple.com/account/resources/certificates/add"
  reveal "$csr"
  cer="$(dragged)"
  [[ -f "$cer" ]] || die "there is no file at \"$cer\". Run this again and drag the .cer in."
  "$OPENSSL" x509 -inform DER -in "$cer" -out "$pem.new" 2>/dev/null \
    || "$OPENSSL" x509 -inform PEM -in "$cer" -out "$pem.new" 2>/dev/null \
    || die "that file is not a certificate."
  name="$(cn "$pem.new")"
  case "$name" in
    "Apple Distribution:"*|"iPhone Distribution:"*) ;;
    *) rm -f "$pem.new"; die "that is a \"$name\" certificate. TestFlight needs \"Apple Distribution\": run this again and pick that kind." ;;
  esac
  [[ "$("$OPENSSL" x509 -in "$pem.new" -noout -modulus | "$OPENSSL" sha256)" == "$print_of_key" ]] \
    || { rm -f "$pem.new"; die "that certificate was not made from this Mac's request file ($csr). Run this again and upload that file."; }
  mv "$pem.new" "$pem"
fi
name="$(cn "$pem")"
team="$("$OPENSSL" x509 -in "$pem" -noout -subject -nameopt multiline,utf8 | sed -n 's/^ *organizationalUnitName *= *//p' | head -1)"
[[ "$team" =~ ^[A-Z0-9]{10}$ ]] || die "the certificate does not name a team (got \"$team\"). Delete $pem and run this again."
note "certificate: $name"

# ---------- 2 and 3. the app's bundle id, and the profile ----------
# What a profile says, read from Apple's signed file. Prints its UUID, or why it does not fit.
read_profile() {
  "$OPENSSL" smime -inform der -verify -noverify -in "$1" -out "$work/profile.plist" 2>/dev/null || { echo "that file is not a provisioning profile."; return 1; }
  "$OPENSSL" x509 -in "$pem" -outform DER -out "$work/certificate.der"
  python3 - "$work/profile.plist" "$work/certificate.der" "$team.$BUNDLE_ID" <<'PY'
import datetime, plistlib, sys
p = plistlib.load(open(sys.argv[1], "rb"))
cert, app = open(sys.argv[2], "rb").read(), sys.argv[3]
rights = p.get("Entitlements", {})
why = None
if rights.get("application-identifier") != app:
    why = f"that profile is for {rights.get('application-identifier')}, not {app}. Pick the App ID \"Droplet demo\" when you make it."
elif "ProvisionedDevices" in p or p.get("ProvisionsAllDevices") or rights.get("get-task-allow"):
    why = "that profile is not an \"App Store Connect\" one (it is for development or named devices). Make one under Distribution > App Store Connect."
elif cert not in p.get("DeveloperCertificates", []):
    why = "that profile was made for another certificate. Make it again and tick the certificate you made in step 1 (the newest Distribution one)."
elif p["ExpirationDate"] < datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None):
    why = "that profile has run out. Make a new one."
print(why or p["UUID"])
sys.exit(1 if why else 0)
PY
}
if [[ ! -s "$profile" ]]; then
  say "2/6 The app's name for itself at Apple (developer.apple.com)"
  note "A browser page opens: Register a new identifier."
  note "  1. keep \"App IDs\", Continue; keep \"App\", Continue"
  note "  2. Description: Droplet demo"
  note "  3. Bundle ID: keep \"Explicit\" and type  $BUNDLE_ID"
  note "  4. tick nothing under Capabilities; Continue, then Register"
  note "(If Apple says the identifier is not available and it is already in your list, that is fine.)"
  show "https://developer.apple.com/account/resources/identifiers/add/bundleId"
  read -r -p "   (Return when it is registered) " _ || die "no answer. Run this again to carry on."

  say "3/6 The profile (developer.apple.com)"
  note "A browser page opens: Register a new provisioning profile."
  note "  1. under Distribution choose \"App Store Connect\", Continue"
  note "  2. App ID: Droplet demo ($BUNDLE_ID), Continue"
  note "  3. tick the certificate you just made (the newest \"Distribution\" one), Continue"
  note "  4. Provisioning Profile Name: Droplet demo TestFlight; Generate, then Download"
  note "Then drag the downloaded file (.mobileprovision) into this window and press Return."
  show "https://developer.apple.com/account/resources/profiles/add"
  got="$(dragged)"
  [[ -f "$got" ]] || die "there is no file at \"$got\". Run this again and drag the profile in."
  said="$(read_profile "$got")" || die "$said Run this again to carry on."
  cp "$got" "$profile"
fi
profile_id="$(read_profile "$profile")" || { mv "$profile" "$profile.old"; die "$profile_id (The saved profile was set aside.) Run this again to make a new one."; }
note "profile: $profile_id, for $team.$BUNDLE_ID"

# ---------- 4. the key that uploads ----------
p8="$(find "$DIR" -maxdepth 1 -name 'AuthKey_*.p8' | head -1)"
issuerfile="$DIR/issuer-id"
if [[ -z "$p8" && -d "$LAKE_KEYS" ]]; then
  p8="$(find "$LAKE_KEYS" -maxdepth 1 -name 'AuthKey_*.p8' | head -1)"
  [[ -z "$p8" || ! -s "$LAKE_KEYS/issuer-id" ]] || issuerfile="$LAKE_KEYS/issuer-id"
  [[ -z "$p8" ]] || note "upload key: Lake's notarization key ($(basename "$p8"), role Developer)"
fi
if [[ -z "$p8" ]]; then
  say "4/6 A key that may upload (appstoreconnect.apple.com)"
  note "A browser page opens: Users and Access > Integrations > App Store Connect API."
  note "  1. if it says so, click \"Request Access\" and agree (first time only)"
  note "  2. under Team Keys click +, name it \"Lake TestFlight\", choose \"Developer\" under Access,"
  note "     then click Generate"
  note "  3. click Download on its row (Apple offers the file once)"
  note "Then drag the downloaded file (AuthKey_XXXXXXXXXX.p8) into this window and press Return."
  show "https://appstoreconnect.apple.com/access/integrations/api"
  got="$(dragged)"
  [[ -f "$got" ]] || die "there is no file at \"$got\". Run this again and drag the .p8 in."
  base="$(basename "$got")"
  [[ "$base" =~ ^AuthKey_[A-Z0-9]{10}\.p8$ ]] || die "\"$base\" is not Apple's file name (AuthKey_XXXXXXXXXX.p8). Drag the file as Apple named it."
  grep -q "BEGIN PRIVATE KEY" "$got" || die "that file is not an API key."
  cp "$got" "$DIR/$base"
  p8="$DIR/$base"
fi
base="$(basename "$p8")"
key_id="${base#AuthKey_}"; key_id="${key_id%.p8}"
if [[ ! -s "$issuerfile" ]]; then
  note "One more thing from that page: the Issuer ID, shown above the list of keys"
  note "(it looks like 69a6de7e-6b7b-47e3-e053-5b8c7c11a4d1). Copy it, paste it here, press Return."
  read -r -p "   > " issuer || die "no answer. Run this again to carry on."
  issuer="$(printf '%s' "$issuer" | tr -d '[:space:]' | tr 'A-F' 'a-f')"
  [[ "$issuer" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] \
    || die "\"$issuer\" is not an Issuer ID. Run this again and paste the one from the page."
  printf '%s' "$issuer" > "$issuerfile"
fi
issuer="$(cat "$issuerfile")"

# Apple's API, with that key. A token Apple accepts for ten minutes: three
# base64url parts, the last one the key's signature of the first two. openssl
# writes the signature as DER; Apple wants the two numbers in it, 32 bytes each.
b64url() { "$OPENSSL" base64 -A | tr '+/' '-_' | tr -d '='; }
token() {
  local head claims der
  head="$(printf '{"alg":"ES256","kid":"%s","typ":"JWT"}' "$key_id" | b64url)"
  claims="$(printf '{"iss":"%s","iat":%s,"exp":%s,"aud":"appstoreconnect-v1"}' "$issuer" "$(date +%s)" "$(($(date +%s) + 600))" | b64url)"
  der="$work/signature.der"
  printf '%s.%s' "$head" "$claims" | "$OPENSSL" dgst -sha256 -sign "$p8" -out "$der" || die "openssl could not sign with $base."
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
refused() { python3 -c 'import json,sys
try: print("; ".join(e.get("detail") or e.get("title") or "" for e in json.load(open(sys.argv[1])).get("errors", [])))
except Exception: print("")' "$work/answer"; }
# Prints the app's id in App Store Connect, or nothing when there is no such app yet.
app_id() {
  local status
  status="$(curl -sS -X GET -o "$work/answer" -w '%{http_code}' -H "Authorization: Bearer $(token)" \
    "$APPLE/apps?filter%5BbundleId%5D=$BUNDLE_ID&limit=200")" || die "could not reach Apple (api.appstoreconnect.apple.com). Nothing was changed on GitHub."
  case "$status" in
    200) ;;
    401) die "Apple refused the key $key_id (\"$(refused)\"). Is the Issuer ID right ($issuer)? Delete $issuerfile to enter it afresh, or delete $p8 if the key was revoked, and run this again." ;;
    403) die "Apple does not let the key $key_id see your apps (\"$(refused)\"). It needs the role Developer: delete $p8 and run this again to make one." ;;
    *) die "Apple answered $status when asked for the app (\"$(refused)\"). Run this again." ;;
  esac
  # the filter also finds longer bundle ids that start the same
  python3 -c 'import json,sys; print(next((a["id"] for a in json.load(open(sys.argv[1]))["data"] if a["attributes"]["bundleId"] == sys.argv[2]), ""))' "$work/answer" "$BUNDLE_ID"
}
say "4/6 Apple: does the key work"
app="$(app_id)"
note "key $key_id is accepted"
# Only an Admin's key may list the account's users, and uploading needs far less.
admin="$(curl -sS -X GET -o "$work/answer" -w '%{http_code}' -H "Authorization: Bearer $(token)" "$APPLE/users?limit=1")" || admin=""
if [[ "$admin" == "200" ]]; then
  note "But it is an Admin key: it can do far more than upload. Better: revoke it in App Store"
  note "Connect (Users and Access > Integrations), delete $p8"
  note "and run this again to make one with the role Developer."
  read -r -p "   (Return to store this key on GitHub anyway, Control-C to stop) " _ || die "no answer. Nothing was changed on GitHub."
fi

# ---------- 5. GitHub ----------
say "5/6 GitHub: the \"$ENVIRONMENT\" environment of $REPO"
# packed afresh each time from the key and the certificate, with a password nobody needs to keep
p12="$work/distribution.p12"
password="$("$OPENSSL" rand -base64 24 | tr -d '\n')"
printf '%s' "$password" > "$work/password"
# Apple's intermediate certificate travels with yours, so the build machine can sign with the full chain
chain="$work/chain.pem"; : > "$chain"
for ca in AppleWWDRCAG3.cer AppleWWDRCAG6.cer AppleWWDRCAG2.cer; do
  if curl -fsSL -o "$work/$ca" "https://www.apple.com/certificateauthority/$ca" 2>/dev/null; then
    "$OPENSSL" x509 -inform DER -in "$work/$ca" >> "$chain" 2>/dev/null || true
  fi
done
if [[ -s "$chain" ]]; then
  "$OPENSSL" pkcs12 -export -inkey "$key" -in "$pem" -certfile "$chain" -name "$name" -out "$p12" -passout "file:$work/password" 2>/dev/null
else
  "$OPENSSL" pkcs12 -export -inkey "$key" -in "$pem" -name "$name" -out "$p12" -passout "file:$work/password" 2>/dev/null
fi || die "could not pack the certificate and its key. Nothing was uploaded."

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
"$OPENSSL" base64 -A -in "$p12" | gh secret set TESTFLIGHT_CERTIFICATE "${scope[@]}"
printf '%s' "$password" | gh secret set TESTFLIGHT_CERTIFICATE_PASSWORD "${scope[@]}"
"$OPENSSL" base64 -A -in "$profile" | gh secret set TESTFLIGHT_PROFILE "${scope[@]}"
printf '%s' "$key_id" | gh secret set TESTFLIGHT_API_KEY_ID "${scope[@]}"
printf '%s' "$issuer" | gh secret set TESTFLIGHT_API_ISSUER "${scope[@]}"
gh secret set TESTFLIGHT_API_KEY_P8 "${scope[@]}" < "$p8"
printf '%s' "$team" | gh secret set TESTFLIGHT_TEAM_ID "${scope[@]}"
note "stored for team $team; only main can use it"

# ---------- 6. the app in App Store Connect ----------
if [[ -z "$app" ]]; then
  say "6/6 The app in App Store Connect (Apple offers no other way than its page)"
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
  say "6/6 The app in App Store Connect is there already"
fi

say "Done. One thing is left on Apple's page, so that builds reach your phone:"
note "A browser page opens: the app's TestFlight tab."
note "  1. in the sidebar, click + next to Internal Testing, name the group \"Team\","
note "     leave \"Enable automatic distribution\" ticked, click Create"
note "  2. in the group, click Invite Testers (the + next to Testers), tick yourself, click Add"
note "Then, on the iPhone: install Apple's TestFlight app and sign in with the same Apple account."
note "Each build from Actions > \"iOS demo to TestFlight\" shows up there some minutes after it is sent."
show "https://appstoreconnect.apple.com/apps/$app/testflight/ios"
