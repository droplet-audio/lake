# Lake developer recipes (https://github.com/casey/just)

default:
    @just --list

# build everything in debug
build:
    cargo build --workspace

# run every Rust test and the UI build
test:
    cargo test --workspace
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
