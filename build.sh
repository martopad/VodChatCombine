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
cp extension/* LICENSE dist/extension/
$bindgen --target web --no-typescript --out-dir dist/extension/pkg target/$target/release/vcc_panel.wasm --out-name panel

# The libraries in the extension are free to use, but whoever gets a copy must also get their licences.
libraries=$(cargo tree --locked -p vcc-panel --target $target -e normal,no-proc-macro --no-dedupe --prefix none --format '{p} {r}')
{
  echo "VodChatCombine contains these libraries by other people:"
  printf '\n\n== Rust standard library, https://github.com/rust-lang/rust\n\n'
  echo "Copyright (c) The Rust Project Developers, see https://thanks.rust-lang.org"
  echo "Copyright (c) 2014 Alex Crichton (dlmalloc)"
  echo "Copyright (c) 2016 Amanieu d'Antras (hashbrown)"
  echo
  sed -n '/^Permission/,$p' LICENSE # the same text
  echo "$libraries" | grep -v '^vcc-' | LC_ALL=C sort -u | while read -r name version url; do
    printf '\n\n== %s %s, %s\n\n' "$name" "${version#v}" "$url"
    set -- "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name-${version#v}"
    for licence in "$1"/LICENSE*; do
      # Where there is a choice, MIT is enough.
      if [ "$licence" = "$1/LICENSE-APACHE" ] && [ -f "$1/LICENSE-MIT" ]; then continue; fi
      cat "$licence"
    done
  done
} > dist/extension/NOTICES.txt

if command -v zip >/dev/null; then
  rm -f dist/vodchatcombine.zip
  (cd dist/extension && zip -qr ../vodchatcombine.zip .)
fi
echo "Built dist/extension"
