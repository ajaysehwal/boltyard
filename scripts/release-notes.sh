#!/usr/bin/env bash
# Prints the text of a GitHub release: the changelog of a version, then its downloads.
# Usage: scripts/release-notes.sh 0.0.6
set -euo pipefail
cd "$(dirname "$0")/.."

version=$1
repo=https://github.com/ajaysehwal/boltyard
files=$repo/releases/download/v$version
guide=$repo/blob/v$version/docs/install.md
previous=$(for file in changelog/*.md; do basename "$file" .md; done | sort -V |
  awk -v version="$version" '$0 == version { print last } { last = $0 }')

# The page of the release shows the date by itself.
sed '1,/^$/d' "changelog/$version.md"
cat <<EOF

## Downloads

| System | App | Command line |
| --- | --- | --- |
| macOS 14.5+, Apple silicon | [Disk image]($files/Boltyard-$version.dmg) · [zip]($files/Boltyard-$version-macos.zip) | [tar.gz]($files/boltyard-cli-$version-macos.tar.gz) |
| Linux, x86_64 | [deb]($files/Boltyard-$version-linux-x86_64.deb) · [rpm]($files/Boltyard-$version-linux-x86_64.rpm) | [tar.gz]($files/boltyard-cli-$version-linux-x86_64.tar.gz) |
| Linux, ARM64 | [deb]($files/Boltyard-$version-linux-aarch64.deb) · [rpm]($files/Boltyard-$version-linux-aarch64.rpm) | [tar.gz]($files/boltyard-cli-$version-linux-aarch64.tar.gz) |

Boltyard needs [Docker](https://docs.docker.com/get-docker/). The downloads are not notarized by Apple, and the Linux packages are not signed. Compare yours with [SHA256SUMS]($files/SHA256SUMS), then follow the [installation guide]($guide), which also covers the first launch on macOS.
EOF
if [ -n "$previous" ]; then
  printf '\n**All changes:** [v%s…v%s](%s/compare/v%s...v%s)\n' "$previous" "$version" "$repo" "$previous" "$version"
fi
