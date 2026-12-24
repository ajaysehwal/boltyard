#!/usr/bin/env bash
# Builds everything that a release offers for one kind of Mac, into dist/.
#
# Usage: scripts/package-macos.sh aarch64-apple-darwin|x86_64-apple-darwin
set -euo pipefail
cd "$(dirname "$0")/.."

target=${1:?give a target, such as aarch64-apple-darwin}
case $target in
  aarch64-apple-darwin) mac=apple-silicon ;;
  x86_64-apple-darwin) mac=intel ;;
  *) echo "unknown target: $target" >&2 && exit 1 ;;
esac
version=$(cargo metadata --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "boltyard-desktop").version')
built=${CARGO_TARGET_DIR:-target}/$target/release

# With CI set, the disk image is made without opening Finder windows.
CI=true pnpm --dir apps/desktop tauri build --bundles app,dmg --target "$target" -- --locked
cargo build --release --locked --package boltyard-cli --target "$target"

# macOS calls a downloaded app damaged if its signature does not cover everything in it.
codesign --verify --deep --strict "$built/bundle/macos/Boltyard.app"

mkdir -p dist
cp "$built"/bundle/dmg/Boltyard_"$version"_*.dmg "dist/Boltyard-$version-$mac.dmg"
ditto -c -k --keepParent "$built/bundle/macos/Boltyard.app" "dist/Boltyard-$version-$mac.zip"
tar -czf "dist/boltyard-cli-$version-$mac.tar.gz" -C "$built" boltyard -C "$PWD" LICENSE
ls -lh dist
