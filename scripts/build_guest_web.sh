#!/bin/bash
# Build the browser guest page's WebAssembly package into website/guest/pkg (committed: the page is served as-is, so
# rebuild and commit it with any change to crates/farder-web). One-time setup:
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.117 --locked     # must match the wasm-bindgen in Cargo.lock
set -e
cd "$(dirname "$0")/.."
# This file is public: no folder names of the computer it was built on (error messages carry source paths).
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$(rustc --print sysroot)=/rust --remap-path-prefix=$(pwd -P)=/farder"
cargo build -p farder-web --target wasm32-unknown-unknown --release
mkdir -p website/guest/pkg
wasm-bindgen --remove-name-section --remove-producers-section --target web --out-dir website/guest/pkg --out-name farder_web target/wasm32-unknown-unknown/release/farder_web.wasm
if grep -aq "$HOME" website/guest/pkg/farder_web_bg.wasm; then echo "the wasm still names $HOME"; exit 1; fi
ls -la website/guest/pkg
