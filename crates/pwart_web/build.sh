#!/bin/sh
# Builds the page into target/web. Needs the tool wasm-bindgen, in the version of Cargo.lock:
#   cargo install wasm-bindgen-cli --version 0.2.131 --locked --root target/tools
set -eu
cd "$(dirname "$0")/../.."
PATH="$PWD/target/tools/bin:$PATH"
cargo build --locked --release -p pwart_web --target wasm32-unknown-unknown
mkdir -p target/web
cp crates/pwart_web/page/* target/web/
wasm-bindgen --target web --no-typescript --out-dir target/web/pkg \
    target/wasm32-unknown-unknown/release/pwart_web.wasm
echo "Serve it with: python3 -m http.server 8321 --bind 127.0.0.1 --directory target/web"
