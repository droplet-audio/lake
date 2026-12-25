# Lake developer recipes (https://github.com/casey/just)

default:
    @just --list

# build everything in debug
build:
    cargo build --workspace

# run every Rust test, the UI's tests and the UI build (Linux: on a virtual display, needs xvfb)
test:
    {{ if os() == "linux" { "xvfb-run -a " } else { "" } }}cargo test --workspace
    cd apps/desktop && pnpm test
    cd apps/desktop && pnpm build

# format and lint
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cd apps/desktop && pnpm lint

# run the desktop app in development (webview + hot reload)
dev:
    cd apps/desktop && pnpm tauri dev

# produce unsigned installers for this OS
bundle:
    cd apps/desktop && pnpm tauri build

# the CLI against a scratch library
cli *ARGS:
    cargo run -q -p lake-cli -- --library ./.lake-dev {{ARGS}}

# build a debug .app bundle and launch it against the scratch library
app:
    cd apps/desktop && pnpm tauri build --debug --bundles app
    LAKE_LIBRARY="$PWD/.lake-dev" target/debug/bundle/macos/Lake.app/Contents/MacOS/Lake > .lake-dev/app.log 2>&1 &

# start the Cut release workflow: `just release patch`, `just release 0.3.0-beta.1 beta` (docs/RELEASING.md)
release WHAT CHANNEL="stable":
    scripts/release/release.sh {{WHAT}} {{CHANNEL}}
