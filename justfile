set positional-arguments
set shell := ["bash", "-euo", "pipefail", "-c"]

# List available commands
default:
    @just --list

# Run read-only checks, lint non-GPUI packages and test the changed ones
check:
    @scripts/route-check check

# Run read-only checks and lint and test every non-GPUI package
check-all:
    @scripts/route-check check-all

# Lint and test the GPUI packages
check-app:
    @scripts/route-check check-app

# Lint and test the named workspace packages, including GPUI if selected
check-pkg +packages:
    @scripts/route-check check-pkg "$@"

# Run cheap read-only checks in parallel, using rroute when RROUTE_HOST is set
check-fast-readonly:
    @if [[ -n ${RROUTE_SIDE:-} || ${RROUTE:-auto} == 0 || \
        ( ${RROUTE:-auto} == auto && -z ${RROUTE_HOST:-} ) ]] || \
        { [[ ${RROUTE:-auto} == auto ]] && ! command -v rroute >/dev/null; }; then \
        exec checkle run fast-readonly; \
    fi; \
    exec rroute run check-fast-readonly

# Run commit-time checks locally without mutating files
pre-commit:
    @checkle run fast-readonly

# Run clippy and fail on any warnings
clippy:
    @checkle run clippy

# Auto-fix clippy warnings
clippy-fix:
    cargo clippy --workspace --fix --allow-dirty --target-dir target/clippy --all-targets -- -D warnings -W clippy::all

# Compare the Rich text preview with Apple Mail's rendering of the fixtures
mail-parity:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build -j 2 -p draftmux --features capture
    out=$(mktemp -d)
    target/debug/draftmux capture --target rich crates/markup/tests/fixtures/rich "$out" >/dev/null
    tools/mail-reference "$out" >/dev/null
    tools/mail-compare "$out"
    echo "Captures and overlays: $out"

# Build target/release/Draftmux.app, ad-hoc signed
app:
    scripts/bundle

# Build target/debug/Draftmux.app, ad-hoc signed
app-debug:
    scripts/bundle --debug

# Build and install Draftmux.app in /Applications and link ~/.local/bin/draftmux
install-app *ARGS:
    scripts/install "$@"

# Open a debug build of this checkout on its own data directory under /tmp
dev-app:
    scripts/dev-app

# Build a Linux debug binary and relocatable tarball (run on Linux)
linux-app:
    scripts/bundle-linux

# Build and install the Linux app for this user (run on Linux)
linux-install:
    scripts/bundle-linux --install

# Build the website, with its changelog page, into a directory
website OUT="target/website":
    tools/build-website "$1"

# Serve the website on localhost, rebuilt as its sources change
website-serve PORT="8000":
    tools/build-website --serve "$1"

# Tag and push a release (patch, minor, major or current) for CI to publish
release BUMP="patch" *ARGS:
    cargo-release --skip-publish "$@"

# Build a signed, notarized release disk image (needs Apple credentials)
release-macos:
    scripts/release-macos

# Build an optimized Linux release tarball (run on Linux)
release-linux:
    scripts/release-linux

# Build an optimized Windows release zip (run in Git Bash on Windows)
release-windows:
    scripts/release-windows

# Print the Homebrew cask for both macOS disk images
homebrew-cask VERSION CHECKSUM_DIR URL HOMEPAGE:
    scripts/homebrew-cask "$@"

# Regenerate macos/dmg from background.svg (needs rsvg-convert and uv)
dmg-layout:
    scripts/generate-macos-dmg-layout

# Test the build, install and release scripts without cargo or credentials
test-scripts:
    scripts/test-route-check
    scripts/test-linux-install
    scripts/test-assemble-macos-app
    scripts/test-install
    scripts/test-install-sh
    scripts/test-create-macos-dmg
    scripts/test-verify-macos-release
    scripts/test-homebrew-cask
    scripts/test-release-credentials

# Lint the shell scripts and hooks
shellcheck:
    shellcheck install.sh scripts/* hooks/*

# Configure Git to use the repository hooks
install-hooks:
    scripts/install-git-hook-shims

# Install local tools used by quality gates
install-quality-tools:
    cargo install checkle cargo-machete
