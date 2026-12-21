#!/bin/bash
# Install Lake on a Mac from Lake's own releases, or replace the copy that is there.
#
#   bash <(curl -fsSL https://raw.githubusercontent.com/droplet-audio/lake/main/scripts/install-macos.sh)
#
# With no options it installs the newest Stable version into Applications and
# opens it. Options:
#
#   --channel beta      take the Beta channel instead of Stable
#   --auto-update       turn on "Check for updates automatically" (Settings > Updates)
#   --open-at-login     turn on "Open Lake at login" (Settings > General)
#   --dock              keep Lake in the Dock
#   --to DIR            install into DIR instead of Applications
#   --no-open           do not open Lake afterwards
#
# What it does, and nothing else: reads the channel file Lake itself reads for
# updates, downloads the app that file names, checks the download against the
# release's SHA256SUMS.txt, and puts Lake.app in place. A copy of Lake that is
# already there is replaced only once the new one is complete, and never by an
# older version. Your library (~/Lake) is not touched. Run it again at any time.
#
# From then on Lake updates itself (docs/RELEASING.md, "What Lake does").
#
# Written for the bash that ships with macOS (3.2).
set -euo pipefail

REPO="${LAKE_REPO:-droplet-audio/lake}"
FEED_BASE="${LAKE_FEED_BASE:-https://github.com/$REPO/releases/download/feed}"
BUNDLE_ID="audio.droplet.lake"   # tauri.conf.json "identifier"; also the launch agent's label
APP_NAME="Lake.app"
EXECUTABLE="Lake"                # tauri.macos.conf.json "mainBinaryName"

channel="stable"
auto_update=0
open_at_login=0
dock=0
launch=1
dest=""

say() { printf '\033[1m%s\033[0m\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }
# text inside XML
xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
usage() {
  cat <<'USAGE'
Install Lake on this Mac from Lake's releases, or replace the copy that is there.

  --channel beta      take the Beta channel instead of Stable
  --auto-update       turn on "Check for updates automatically" (Settings > Updates)
  --open-at-login     turn on "Open Lake at login" (Settings > General)
  --dock              keep Lake in the Dock
  --to DIR            install into DIR instead of Applications
  --no-open           do not open Lake afterwards
USAGE
}

while (( $# )); do
  case "$1" in
    --channel) [[ $# -ge 2 ]] || die "--channel needs stable or beta"; channel="$2"; shift 2 ;;
    --auto-update) auto_update=1; shift ;;
    --open-at-login) open_at_login=1; shift ;;
    --dock) dock=1; shift ;;
    --to) [[ $# -ge 2 ]] || die "--to needs a folder"; dest="$2"; shift 2 ;;
    --no-open) launch=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
done
case "$channel" in stable|beta) ;; *) die "the channel is stable or beta, not \"$channel\"" ;; esac

[[ "$(uname -s)" == "Darwin" ]] || die "this installs Lake on a Mac. For Windows and Linux, download the installer from https://github.com/$REPO/releases"
case "$(uname -m)" in
  arm64) platform="darwin-aarch64" ;;
  x86_64) platform="darwin-x86_64" ;;
  *) die "Lake has no build for this Mac's processor ($(uname -m))" ;;
esac
# https everywhere; plain http only for a feed served from this computer (the tests)
case "$FEED_BASE" in
  https://*|http://127.0.0.1:*|http://localhost:*) ;;
  *) die "LAKE_FEED_BASE must be an https address: $FEED_BASE" ;;
esac

work="$(mktemp -d "${TMPDIR:-/tmp}/lake-install.XXXXXX")"
stage=""
cleanup() { rm -rf "$work"; [[ -z "$stage" ]] || rm -rf "$stage"; }
trap cleanup EXIT

# ---- what the channel offers ----
feed="$work/feed.json"
code="$(curl -sS -L --retry 3 -o "$feed" -w '%{http_code}' "$FEED_BASE/$channel.json")" \
  || die "could not reach $FEED_BASE (are you online?)"
case "$code" in
  200) ;;
  404) die "there is no Lake release on the $channel channel yet" ;;
  *) die "$FEED_BASE/$channel.json answered $code" ;;
esac
# The channel file is written by scripts/release/feed.py (json.dumps, indent 2):
# the version is a top-level line, and each platform is a block with a "url" line.
version="$(sed -n 's/^  "version": "\([^"]*\)",\{0,1\}$/\1/p' "$feed")"
url="$(awk -v key="    \"$platform\": {" '
  $0 == key { inside = 1; next }
  inside && /^    }/ { exit }
  inside && /^      "url": "/ { sub(/^      "url": "/, ""); sub(/",?$/, ""); print; exit }
' "$feed")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || die "the $channel channel file names no version this script can read"
[[ -n "$url" ]] || die "Lake $version has no build for this Mac ($platform)"
case "$url" in
  https://*) ;;
  http://127.0.0.1:*|http://localhost:*) case "$FEED_BASE" in http://*) ;; *) die "the channel file points at this computer: $url" ;; esac ;;
  *) die "the channel file points at something that is not an https address: $url" ;;
esac
archive_name="${url##*/}"
[[ "$archive_name" == *.app.tar.gz ]] || die "the channel file points at $archive_name, not at a Lake.app archive"

# ---- where Lake goes: where it already is, else Applications ----
if [[ -z "$dest" ]]; then
  if [[ -d "/Applications/$APP_NAME" ]]; then dest="/Applications"
  elif [[ -d "$HOME/Applications/$APP_NAME" ]]; then dest="$HOME/Applications"
  elif [[ -w "/Applications" ]]; then dest="/Applications"
  else dest="$HOME/Applications"
  fi
fi
mkdir -p "$dest" || die "cannot make $dest"
dest="$(cd "$dest" && pwd -P)"
[[ -w "$dest" ]] || die "you cannot write to $dest. Pass --to with a folder you can, such as ~/Applications."
app="$dest/$APP_NAME"

plist_value() { defaults read "$1/Contents/Info.plist" "$2" 2>/dev/null || true; }
# 0.3.0-beta.1 -> "0 3 0"; the numbers decide which is newer
core() { local v="${1%%-*}"; echo "${v//./ }"; }
older() {  # is $1 older than $2 by its numbers?
  local a b i x y
  read -r -a a <<<"$(core "$1")"; read -r -a b <<<"$(core "$2")"
  for i in 0 1 2; do
    x="${a[$i]:-0}"; y="${b[$i]:-0}"
    [[ "$x" =~ ^[0-9]+$ && "$y" =~ ^[0-9]+$ ]] || return 1
    (( 10#$x < 10#$y )) && return 0
    (( 10#$x > 10#$y )) && return 1
  done
  return 1
}

installed=""
[[ -d "$app" ]] && installed="$(plist_value "$app" CFBundleShortVersionString)"
install=1
if [[ -n "$installed" ]]; then
  if [[ "$installed" == "$version" && -x "$app/Contents/MacOS/$EXECUTABLE" ]]; then
    say "Lake $version is already in $dest"
    install=0
  elif older "$version" "$installed"; then
    say "Lake $installed is in $dest, newer than $channel's $version. Leaving it as it is."
    install=0
    version="$installed"
  fi
fi

# Replacing the app under a running Lake would pull the floor from under a
# recording or an import, and a running Lake writes its own update settings.
if (( install || auto_update )); then
  if pgrep -x "$EXECUTABLE" >/dev/null 2>&1 || pgrep -x lake-desktop >/dev/null 2>&1; then
    die "Lake is open. Quit it (Lake > Quit Lake), then run this again."
  fi
fi

if (( install )); then

  say "Downloading Lake $version ($channel)"
  curl -f -L --retry 3 --progress-bar -o "$work/$archive_name" "$url" || die "the download failed: $url"
  curl -fsS -L --retry 3 -o "$work/SHA256SUMS.txt" "${url%/*}/SHA256SUMS.txt" \
    || die "could not download the release's checksums (${url%/*}/SHA256SUMS.txt)"
  expected="$(awk -v f="$archive_name" '$2 == f || $2 == "*" f { print $1; exit }' "$work/SHA256SUMS.txt")"
  [[ -n "$expected" ]] || die "the release's SHA256SUMS.txt does not list $archive_name"
  actual="$(shasum -a 256 "$work/$archive_name" | awk '{ print $1 }')"
  [[ "$actual" == "$expected" ]] || die "the download does not match the release's checksum. Nothing was installed. Try again."

  # unpacked beside its destination, so the last step is a rename and not a copy
  stage="$(mktemp -d "$dest/.lake-install.XXXXXX")"
  tar -xzf "$work/$archive_name" -C "$stage" || die "could not unpack the download. Nothing was installed."
  new="$stage/$APP_NAME"
  [[ -d "$new" ]] || die "the download holds no $APP_NAME. Nothing was installed."
  [[ "$(plist_value "$new" CFBundleIdentifier)" == "$BUNDLE_ID" ]] || die "the download is not Lake. Nothing was installed."
  got="$(plist_value "$new" CFBundleShortVersionString)"
  [[ "$got" == "$version" ]] || die "the download is Lake $got, not $version. Nothing was installed."
  [[ -x "$new/Contents/MacOS/$EXECUTABLE" ]] || die "the download has no program inside. Nothing was installed."
  # set by browsers, not by curl; removed in case the archive carried it
  xattr -dr com.apple.quarantine "$new" 2>/dev/null || true

  if [[ -e "$app" ]]; then
    mv "$app" "$stage/previous.app" || die "could not move the old Lake aside. Nothing was changed."
  fi
  if ! mv "$new" "$app"; then
    [[ -e "$stage/previous.app" ]] && mv "$stage/previous.app" "$app"
    die "could not put Lake in $dest. The copy you had is back in place."
  fi
  rm -rf "$stage"; stage=""
  if [[ -n "$installed" ]]; then say "Lake $installed was replaced by $version in $dest"; else say "Lake $version is in $dest"; fi
fi

# ---- the options: each is a switch in Lake's Settings, set here so you need not ----
if (( auto_update )); then
  # src-tauri/src/updates/rules.rs "Prefs"; Lake fills in the rest
  prefs_dir="$HOME/Library/Application Support/$BUNDLE_ID"
  mkdir -p "$prefs_dir"
  printf '{\n  "auto": true,\n  "channel": "%s"\n}\n' "$channel" > "$prefs_dir/updates.json.tmp"
  mv "$prefs_dir/updates.json.tmp" "$prefs_dir/updates.json"
  say "Automatic updates are on ($channel channel)"
fi

if (( open_at_login )); then
  # the file Lake's own switch writes (src-tauri/src/login_item.rs)
  agents="$HOME/Library/LaunchAgents"
  mkdir -p "$agents"
  cat > "$agents/$BUNDLE_ID.plist.tmp" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
  <key>Label</key>
  <string>$BUNDLE_ID</string>
  <key>AssociatedBundleIdentifiers</key>
  <array><string>$BUNDLE_ID</string></array>
  <key>ProgramArguments</key>
  <array><string>$(xml "$app/Contents/MacOS/$EXECUTABLE")</string></array>
  <key>RunAtLoad</key>
  <true/>
  <key>AbandonProcessGroup</key>
  <true/>
  </dict>
</plist>
EOF
  mv "$agents/$BUNDLE_ID.plist.tmp" "$agents/$BUNDLE_ID.plist"
  say "Lake opens when you log in"
fi

if (( dock )); then
  if defaults read com.apple.dock persistent-apps 2>/dev/null | grep -Fq "/$APP_NAME"; then
    say "Lake is in the Dock already"
  else
    tile="<dict><key>tile-data</key><dict><key>file-data</key><dict><key>_CFURLString</key><string>$(xml "$app")</string><key>_CFURLStringType</key><integer>0</integer></dict></dict></dict>"
    defaults write com.apple.dock persistent-apps -array-add "$tile"
    killall Dock 2>/dev/null || true
    say "Lake is in the Dock"
  fi
fi

if (( launch )); then
  open "$app"
fi

echo
echo "Lake $version: $app"
if (( auto_update )); then
  echo "It checks for a new version once a day and installs it when you quit or click Restart to update."
else
  echo "To have it update itself: Settings > Updates > Check for updates automatically."
fi
