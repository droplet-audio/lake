#!/bin/bash
# Builds Lake's core (crates/lake-ffi) for the iPhone or the simulator and
# puts liblake_ffi.a where the Xcode project looks for it. Xcode runs this
# before each build; by hand: PLATFORM_NAME=iphoneos apps/ios/scripts/build-core.sh
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "$here/../.." && pwd)"
platform="${PLATFORM_NAME:-iphoneos}"
case "$platform" in
    iphoneos) target=aarch64-apple-ios ;;
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *) echo "build-core: unknown platform $platform" >&2; exit 1 ;;
esac
# set by a caller that built the library already
[ -n "${LAKE_CORE_SKIP:-}" ] && exit 0
profile="${LAKE_CORE_PROFILE:-release}"
flag=""; [ "$profile" = release ] && flag="--release"

# Xcode's environment points every compiler at the iPhone SDK, which breaks
# the parts of the build that run on the Mac. Start from a clean one.
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
path="$cargo_home/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/local/opt/rustup/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
found=""
IFS=: read -ra dirs <<<"$path"
for dir in "${dirs[@]}"; do
    [ -z "$found" ] && [ -x "$dir/cargo" ] && found="$dir/cargo"
done
if [ -z "$found" ]; then
    echo "error: build-core: cargo not found in $cargo_home/bin or Homebrew. Install Rust: https://rustup.rs" >&2
    exit 1
fi
run() { env -i HOME="$HOME" PATH="$path" CARGO_HOME="$cargo_home" \
    ${RUSTUP_HOME:+RUSTUP_HOME="$RUSTUP_HOME"} IPHONEOS_DEPLOYMENT_TARGET=18.0 "$@"; }

run rustup target add "$target" >/dev/null 2>&1 || true
(cd "$repo" && run cargo build -p lake-ffi $flag --target "$target")
mkdir -p "$here/build/core/$platform"
cp "$repo/target/$target/$profile/liblake_ffi.a" "$here/build/core/$platform/liblake_ffi.a"
