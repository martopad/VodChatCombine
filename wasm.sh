# Used by build.sh and check.sh: `wasm_cargo build ...` runs cargo for WebAssembly.
target=wasm32-unknown-unknown

wasm_cargo() {
  command=$1
  shift
  if [ -d "$(rustc --print sysroot)/lib/rustlib/$target/lib" ]; then
    cargo "$command" --locked --target $target "$@"
  else
    # No wasm32 target installed (as on Gentoo without USE=wasm): build it from Rust's own sources.
    echo "No $target target found; building the standard library from source." >&2
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=${WASM_LD:-wasm-ld} RUSTC_BOOTSTRAP=1 \
      cargo "$command" --locked --target $target -Z build-std=std,panic_abort,test "$@"
  fi
}

# Installs the wasm-bindgen tools that match Cargo.lock into .tools/.
wasm_tools() {
  version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)
  if [ "$(.tools/bin/wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $version" ]; then
    cargo install --quiet --root .tools --version "$version" --locked wasm-bindgen-cli
  fi
}
