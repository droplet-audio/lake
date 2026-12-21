#!/usr/bin/env bash
# One-time setup for the Cut release workflow. Run it once, from any folder, on your Mac:
#
#   bash <(gh api -H "Accept: application/vnd.github.raw" "repos/droplet-audio/lake/contents/scripts/release/setup-cut-release.sh")
#   (or, in a clone:  scripts/release/setup-cut-release.sh)
#
# main takes changes only through reviewed pull requests and release tags come
# only from admins. A workflow is neither, so cut-release.yml could not push the
# release commit or its tag. This gives that one workflow a way in:
#
#   deploy key      a new SSH key that can write to this repository and nothing
#                   else. The private half goes to GitHub and is deleted here;
#                   nobody keeps a copy, and a lost key is replaced by running
#                   this again with --new-key.
#   GitHub secret   CUT_RELEASE_DEPLOY_KEY, only in the "cut-release" environment:
#                   only main can use it, and only the job that pushes the
#                   release commit (it runs git and nothing else) asks for it
#   rulesets        "Deploy keys" joins the bypass list of the two rulesets
#                   that would refuse the push
#
# What the key can do if it leaks: push to main without review and make release
# tags, until you delete it (Settings > Deploy keys). It cannot sign an update:
# that key is elsewhere and still waits for your approval at every release.
#
# Safe to run again: with everything in place it changes nothing.
#
#   LAKE_REPO   default droplet-audio/lake
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
ENVIRONMENT="cut-release"            # cut-release.yml names it; keep the two in step
SECRET="CUT_RELEASE_DEPLOY_KEY"      # and this
TITLE="Cut release workflow"
RULESETS=("main: reviewed pull requests with green CI" "release tags: admins only")
NEW_KEY=0
case "${1:-}" in
  "") ;;
  --new-key) NEW_KEY=1 ;;
  *) echo "usage: $0 [--new-key]" >&2; exit 2 ;;
esac

say() { printf '\033[1m%s\033[0m\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

command -v gh >/dev/null || die "GitHub's command line tool is missing. Install it with:  brew install gh   then run this again."
command -v ssh-keygen >/dev/null || die "ssh-keygen is missing."
gh auth status -h github.com >/dev/null 2>&1 || { say "Sign in to GitHub first:"; gh auth login -h github.com -w; }
[[ "$(gh api "repos/$REPO" --jq .permissions.admin 2>/dev/null)" == "true" ]] \
  || die "gh is not signed in as an admin of $REPO. Nothing was changed."

# ---- what is there now (read everything before changing anything) ----
key_ids="$(gh api "repos/$REPO/keys?per_page=100" --jq ".[] | select(.title == \"$TITLE\") | .id")" \
  || die "could not list the deploy keys of $REPO. Nothing was changed."
have_secret=0
if gh api "repos/$REPO/environments/$ENVIRONMENT" >/dev/null 2>&1; then
  secrets="$(gh secret list -e "$ENVIRONMENT" -R "$REPO")" \
    || die "could not list the secrets of the \"$ENVIRONMENT\" environment. Nothing was changed."
  if grep -q "^$SECRET\b" <<<"$secrets"; then have_secret=1; fi
fi
ruleset_ids=()
for name in "${RULESETS[@]}"; do
  id="$(gh api "repos/$REPO/rulesets?per_page=100&includes_parents=false" --jq ".[] | select(.name == \"$name\") | .id")" \
    || die "could not list the rulesets of $REPO. Nothing was changed."
  ruleset_ids+=("${id%%$'\n'*}")
done

# ---- the environment: main only ----
gh api -X PUT "repos/$REPO/environments/$ENVIRONMENT" \
  -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true' >/dev/null \
  || die "could not create the \"$ENVIRONMENT\" environment on $REPO."
policies="$(gh api "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" --jq '.branch_policies[] | "\(.type // "branch"):\(.name)"')" \
  || die "could not read the \"$ENVIRONMENT\" environment's rules. No key was made."
grep -qx 'branch:main' <<<"$policies" \
  || gh api -X POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" -f name=main -f type=branch >/dev/null \
  || die "could not limit the \"$ENVIRONMENT\" environment to main. No key was made."
extra="$(grep -vx 'branch:main' <<<"$policies" || true)"
[[ -z "$extra" ]] || die "the \"$ENVIRONMENT\" environment also lets these use the key: $(tr '\n' ' ' <<<"$extra"). Remove them under Settings > Environments > $ENVIRONMENT, then run this again. No key was made."
say "The \"$ENVIRONMENT\" environment: main only"

# ---- the key ----
if [[ -n "$key_ids" && "$key_ids" != *$'\n'* && $have_secret == 1 && $NEW_KEY == 0 ]]; then
  say "The deploy key and its secret are in place (not changed)"
else
  # GitHub never shows a secret again, so a half-finished or doubtful pair is replaced whole
  for id in $key_ids; do
    gh api -X DELETE "repos/$REPO/keys/$id" >/dev/null || die "could not delete the old deploy key $id."
  done
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  ssh-keygen -q -t ed25519 -N "" -C "lake cut-release" -f "$work/key"
  gh api -X POST "repos/$REPO/keys" -f title="$TITLE" -f key="$(cat "$work/key.pub")" -F read_only=false >/dev/null \
    || die "GitHub refused the deploy key. If the organization has deploy keys turned off, turn them on under the organization's Settings > Deploy keys, then run this again."
  gh secret set "$SECRET" -e "$ENVIRONMENT" -R "$REPO" < "$work/key" \
    || die "the deploy key was added but its secret was not saved. Run this again: it replaces both."
  rm -rf "$work"
  trap - EXIT
  say "Made a deploy key and saved it as $SECRET in the \"$ENVIRONMENT\" environment (no copy is kept here)"
fi

# ---- the rulesets let deploy keys through ----
for i in "${!RULESETS[@]}"; do
  name="${RULESETS[$i]}"; id="${ruleset_ids[$i]}"
  if [[ -z "$id" ]]; then
    say "No ruleset \"$name\" on $REPO: nothing to change there"
    continue
  fi
  if [[ "$(gh api "repos/$REPO/rulesets/$id" --jq '[.bypass_actors[]? | select(.actor_type == "DeployKey")] | length')" != 0 ]]; then
    say "Ruleset \"$name\": deploy keys already pass (not changed)"
    continue
  fi
  gh api "repos/$REPO/rulesets/$id" --jq '{name, target, enforcement, conditions, rules,
      bypass_actors: ((.bypass_actors // []) + [{actor_id: null, actor_type: "DeployKey", bypass_mode: "always"}])}' \
    | gh api -X PUT "repos/$REPO/rulesets/$id" --input - >/dev/null \
    || die "could not add deploy keys to the bypass list of \"$name\". Add \"Deploy keys\" by hand under Settings > Rules > Rulesets > $name > Bypass list."
  say "Ruleset \"$name\": deploy keys now pass"
done

cat <<TXT

Done. To release:  Actions > Cut release > Run workflow   (or: just release patch)
  https://github.com/$REPO/actions/workflows/cut-release.yml
TXT
