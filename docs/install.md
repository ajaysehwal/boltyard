[Boltyard](../README.md) / [Guides](../README.md#guides)

# Install Boltyard

The desktop app and the CLI are separate downloads. Both use the same Docker engine and network files.

Boltyard needs [Docker](https://docs.docker.com/get-docker/) and one of these:

- a Mac with Apple silicon (M1 or newer) and macOS 14.5 or newer
- Linux on x86_64 or ARM64, such as Ubuntu 24.04, Debian 13, Fedora 40, or newer

Get it from [Releases](https://github.com/ajaysehwal/boltyard/releases). Linux downloads start with v0.0.5. For earlier releases, [build from source](#build-from-source).

| Download | For |
| --- | --- |
| `Boltyard-<version>.dmg` | Installing the app |
| `Boltyard-<version>-macos.zip` | The app without a disk image |
| `boltyard-cli-<version>-macos.tar.gz` | The `boltyard` command |
| `Boltyard-<version>-linux-<processor>.deb` | Installing the app on Ubuntu and Debian |
| `Boltyard-<version>-linux-<processor>.rpm` | Installing the app on Fedora |
| `boltyard-cli-<version>-linux-<processor>.tar.gz` | The `boltyard` command |

For the CLI, extract the archive and put the `boltyard` executable in a directory on your `PATH`.
Run `boltyard help` to check the installation.

Before opening a download, run `shasum -a 256 FILENAME` with the downloaded file’s name.
Compare the result with `SHA256SUMS` in the same release. Stop if the values differ.

## macOS

Open the disk image and drag Boltyard to Applications.

**The first time, macOS says that it cannot verify Boltyard**, because Apple has not notarized it. Choose
Done, then open System Settings > Privacy & Security and choose **Open Anyway**. The same goes for the
command line.

## Linux

Run the command for your distribution from the download directory.

| Distribution | Install the app |
| --- | --- |
| Ubuntu or Debian | `sudo apt install ./Boltyard-*.deb` |
| Fedora | `sudo dnf install ./Boltyard-*.rpm` |

Your user has to be allowed to use Docker. If `docker ps` only works with `sudo`, run
`sudo usermod -aG docker $USER`, then log out and in again. Members of that group can do everything that
root can. [Rootless Docker](https://docs.docker.com/engine/security/rootless/) and Docker Desktop work
without it. Boltyard uses the current Docker context, or `DOCKER_HOST` if that is set.

## Updates

When Boltyard opens, it asks GitHub for the latest version and tells you if there is a newer one. It
downloads nothing by itself. Installing the new version over the old one keeps your networks.

<picture>
<source media="(prefers-color-scheme: light)" srcset="update-light.webp">
<img alt="A message at the bottom right of the app says that a newer version is available, with buttons to download it or not now" src="update.webp">
</picture>

Boltyard never collects data. The request says nothing about you, your version or your networks, but like any
website, GitHub sees your IP address. To turn it off, open Settings and switch off **Check when Boltyard
opens**. **Check for updates** in the same place still works.

## Build from source

For a source build, install [Rust](https://rustup.rs) 1.90 or newer, Node.js and [pnpm](https://pnpm.io).

On Linux, install [Tauri’s system libraries](https://v2.tauri.app/start/prerequisites/#linux) first.

```bash
git clone https://github.com/ajaysehwal/boltyard.git
cd boltyard
```

For the CLI, run `cargo install --locked --path crates/cli`.

For the desktop app, run `pnpm install --frozen-lockfile`, then choose one build.

| Platform | Build command | Output directory |
| --- | --- | --- |
| macOS | `pnpm --dir apps/desktop tauri build --bundles app` | `target/release/bundle/macos` |
| Debian or Ubuntu | `pnpm --dir apps/desktop tauri build --bundles deb` | `target/release/bundle/deb` |
| Fedora | `pnpm --dir apps/desktop tauri build --bundles rpm` | `target/release/bundle/rpm` |

Next, [send your first payment](../README.md#first-payment).
