#!/bin/sh
# Build a universal (Apple silicon + Intel) canon-util and package it in dist/.
# Needs: rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -eu
cd "$(dirname "$0")/.."
# Keep local paths (home directory, project folder) out of the binary.
export RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$(pwd)=/build"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
mkdir -p dist
lipo -create -output dist/canon-util \
  target/aarch64-apple-darwin/release/canon-util \
  target/x86_64-apple-darwin/release/canon-util
codesign --force -s - dist/canon-util   # ad-hoc signature
archive="canon-util-$version-macos-universal.tar.gz"
tar -C dist -czf "dist/$archive" canon-util
(cd dist && shasum -a 256 "$archive" > "$archive.sha256")
lipo -info dist/canon-util
echo "dist/$archive"
