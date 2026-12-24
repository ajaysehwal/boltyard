#!/usr/bin/env bash
# Builds everything that a release offers for macOS on Apple silicon, into dist/.
set -euo pipefail
cd "$(dirname "$0")/.."

target=aarch64-apple-darwin
version=$(cargo metadata --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "boltyard-desktop").version')
built=${CARGO_TARGET_DIR:-target}/$target/release

# With CI set, the disk image is made without opening Finder windows.
CI=true pnpm --dir apps/desktop tauri build --bundles app,dmg --target "$target" -- --locked
cargo build --release --locked --package boltyard-cli --target "$target"

# macOS calls a downloaded app damaged if its signature does not cover everything in it.
codesign --verify --deep --strict "$built/bundle/macos/Boltyard.app"

mkdir -p dist
cp "$built"/bundle/dmg/Boltyard_"$version"_*.dmg "dist/Boltyard-$version.dmg"
ditto -c -k --keepParent "$built/bundle/macos/Boltyard.app" "dist/Boltyard-$version-macos.zip"
tar -czf "dist/boltyard-cli-$version-macos.tar.gz" -C "$built" boltyard -C "$PWD" LICENSE
ls -lh dist
