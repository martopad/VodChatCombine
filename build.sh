#!/bin/sh
# Builds the extension into dist/. Needs Rust.
set -eu
cd "$(dirname "$0")"
. ./wasm.sh

# Keep the names of local folders out of the result, so that it is the same wherever it is built.
export RUSTFLAGS="--remap-path-prefix=$PWD=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"
wasm_cargo build --release -p vcc-panel

wasm_tools
rm -rf dist/extension
mkdir -p dist/extension
cp extension/* LICENSE dist/extension/
.tools/bin/wasm-bindgen --target web --no-typescript --out-dir dist/extension/pkg --out-name panel \
  "${CARGO_TARGET_DIR:-target}/$target/release/vcc_panel.wasm"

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
