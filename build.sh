#!/bin/sh
# Builds the extension into dist/. Needs Rust; installs the matching wasm-bindgen into .tools/.
set -eu
cd "$(dirname "$0")"
target=wasm32-unknown-unknown

if [ -d "$(rustc --print sysroot)/lib/rustlib/$target/lib" ]; then
  cargo build --release -p vcc-panel --target $target
else
  # No wasm32 target installed (as on Gentoo without USE=wasm): build it from Rust's own sources.
  echo "No $target target found; building the standard library from source." >&2
  CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=${WASM_LD:-wasm-ld} RUSTC_BOOTSTRAP=1 \
    cargo build --release -p vcc-panel --target $target -Z build-std=std,panic_abort
fi

version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)
bindgen=.tools/bin/wasm-bindgen
if [ "$($bindgen --version 2>/dev/null)" != "wasm-bindgen $version" ]; then
  cargo install --quiet --root .tools --version "$version" --locked wasm-bindgen-cli
fi

rm -rf dist/extension
mkdir -p dist/extension
cp extension/* dist/extension/
$bindgen --target web --no-typescript --out-dir dist/extension/pkg target/$target/release/vcc_panel.wasm --out-name panel

if command -v zip >/dev/null; then
  rm -f dist/vodchatcombine.zip
  (cd dist/extension && zip -qr ../vodchatcombine.zip .)
fi
echo "Built dist/extension"
