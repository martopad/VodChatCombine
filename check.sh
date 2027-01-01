#!/bin/sh
# Every check that must pass before a commit. GitHub runs the same ones.
# Checks whose tools are missing are skipped; with --all they fail instead.
set -eu
cd "$(dirname "$0")"
. ./wasm.sh

all=${1:-}
step() { printf '\n== %s\n' "$1"; }
skip() {
  echo "Skipped: needs $1."
  if [ "$all" = --all ]; then exit 1; fi
  skipped=1
}

step "Formatting"
cargo fmt --check

step "Linting"
cargo clippy --locked --workspace --all-targets -- -D warnings
wasm_cargo clippy -p vcc-panel --all-targets -- -D warnings

step "Core tests"
cargo test --locked --quiet -p vcc-core

step "Panel tests in Firefox"
if driver=$(command -v geckodriver); then
  wasm_tools
  CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=$PWD/.tools/bin/wasm-bindgen-test-runner \
    GECKODRIVER=$driver WASM_BINDGEN_TEST_TIMEOUT=180 wasm_cargo test -p vcc-panel
else
  skip "geckodriver (https://github.com/mozilla/geckodriver/releases)"
fi

step "Libraries"
if command -v cargo-deny >/dev/null; then
  cargo deny check
else
  skip "cargo-deny (cargo install cargo-deny)"
fi

printf '\nAll checks passed%s.\n' "${skipped:+, except those skipped}"
