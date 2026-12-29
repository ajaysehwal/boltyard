#!/usr/bin/env bash
# Builds everything that a release offers for Linux, for the processor it runs on, into dist/.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(cargo metadata --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "boltyard-desktop").version')
built=${CARGO_TARGET_DIR:-target}/release
name=$version-linux-$(uname -m)

# Programs need the C library that they were built with, or a newer one. The package for Fedora leaves
# that out, because every Fedora with support has it.
libc=$(ldd --version | sed -nE '1s/.* ([0-9.]+)$/\1/p')
pnpm --dir apps/desktop tauri build --bundles deb,rpm \
  --config '{"bundle":{"linux":{"deb":{"depends":["xdg-utils","libc6 (>= '"$libc"')"]}}}}' -- --locked
cargo build --release --locked --package boltyard-cli

mkdir -p dist
cp "$built"/bundle/deb/Boltyard_"$version"_*.deb "dist/Boltyard-$name.deb"
cp "$built"/bundle/rpm/Boltyard-"$version"-*.rpm "dist/Boltyard-$name.rpm"
tar -czf "dist/boltyard-cli-$name.tar.gz" -C "$built" boltyard -C "$PWD" LICENSE
ls -lh dist
