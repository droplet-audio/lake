#!/usr/bin/env bash
# Give the release build what it needs to sign and notarize Lake for macOS.
# Run once Apple has approved the Developer Program membership and you have
# downloaded the two files (docs/RELEASING.md, "Apple signing"):
#
#   scripts/release/setup-apple.sh ~/Downloads/Certificates.p12 ~/Downloads/AuthKey_ABCDE12345.p8 <issuer-id>
#
# It asks for the .p12 password (typed, not shown), checks that the certificate
# is a "Developer ID Application" one with its private key, and stores six
# secrets in the "release-apple" environment: only release tags and main can use
# it, and only the macOS build job asks for it. They are kept apart from the
# updater key (the "release" environment), which no build job can read.
# Running it again replaces the six secrets with the files you give it.
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

p12="${1:-}"; p8="${2:-}"; issuer="${3:-}"
[[ -f "$p12" && -f "$p8" && -n "$issuer" ]] || die "usage: $0 <certificate.p12> <AuthKey_KEYID.p8> <issuer-id>"
command -v gh >/dev/null || die "install GitHub's tool first: brew install gh"

key_id="$(basename "$p8" .p8)"; key_id="${key_id#AuthKey_}"
[[ "$key_id" =~ ^[A-Z0-9]{10}$ ]] || die "can't read the key id from $(basename "$p8"); keep Apple's file name AuthKey_<KEYID>.p8"
[[ "$issuer" =~ ^[0-9a-f-]{36}$ ]] || die "the issuer id looks like 69a6de7e-...-...: copy it from App Store Connect > Users and Access > Integrations"

read -r -s -p "Password of $(basename "$p12"): " pw; echo
# -legacy is needed by OpenSSL 3 for Keychain exports; LibreSSL (macOS) has no such flag
ossl() { openssl pkcs12 "$@" -legacy 2>/dev/null || openssl pkcs12 "$@"; }
subject="$(ossl -in "$p12" -passin "pass:$pw" -nokeys -clcerts | openssl x509 -noout -subject -nameopt multiline,utf8 2>/dev/null \
  | sed -n 's/^ *commonName *= *//p' | head -1)" || true
[[ -n "$subject" ]] || die "could not open the certificate: wrong password, or not a .p12"
[[ "$subject" == "Developer ID Application:"* ]] || die "this is a \"$subject\" certificate; Lake needs \"Developer ID Application\""
ossl -in "$p12" -passin "pass:$pw" -nocerts -nodes 2>/dev/null | grep -q "PRIVATE KEY" \
  || die "the .p12 has no private key: export it from Keychain Access with the key (right-click the certificate > Export)"

ENVIRONMENT="release-apple"   # release.yml's build-mac job names it; keep the two in step
gh api -X PUT "repos/$REPO/environments/$ENVIRONMENT" \
  -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true' >/dev/null \
  || die "could not create the \"$ENVIRONMENT\" environment on $REPO (you need admin rights). Nothing was uploaded."
policies="$(gh api "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" --jq '.branch_policies[] | "\(.type // "branch"):\(.name)"')" \
  || die "could not read the \"$ENVIRONMENT\" environment's rules. Nothing was uploaded."
grep -qx 'tag:v\*' <<<"$policies" \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name='v*' -f type=tag >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to release tags. Nothing was uploaded."
grep -qx 'branch:main' <<<"$policies" \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name=main -f type=branch >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to main. Nothing was uploaded."
scope=(-R "$REPO" -e "$ENVIRONMENT")

base64 < "$p12" | tr -d '\n' | gh secret set APPLE_CERTIFICATE "${scope[@]}"
printf '%s' "$pw" | gh secret set APPLE_CERTIFICATE_PASSWORD "${scope[@]}"
printf '%s' "$subject" | gh secret set APPLE_SIGNING_IDENTITY "${scope[@]}"
printf '%s' "$key_id" | gh secret set APPLE_API_KEY "${scope[@]}"
printf '%s' "$issuer" | gh secret set APPLE_API_ISSUER "${scope[@]}"
gh secret set APPLE_API_KEY_P8 "${scope[@]}" < "$p8"

cat <<EOF

Done. The next release build signs as:
  $subject
and notarizes with API key $key_id. Keep the .p12, its password and the .p8 in
your password manager; Apple lets you download the .p8 only once.
A release that is still a draft can be built again, signed this time:
  gh workflow run release.yml -R $REPO -f tag=v<version>
A published one never changes; the next version you release is signed.
EOF
