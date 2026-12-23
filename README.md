# Boltyard

[![CI](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml/badge.svg)](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Lightning networks for local development.** Start real LND and Core Lightning nodes in seconds, open
channels by dragging between them, and test with your phone. A small, fast alternative to
[Polar](https://github.com/jamaljsr/polar), with a desktop app and a command line over one Rust
engine. Regtest only.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/overview-dark.png">
  <img alt="A network of three Lightning nodes and Bitcoin Core, with the balances and channels of one node" src="docs/overview-light.png">
</picture>

## At a glance

| | |
| --- | --- |
| **0.27 s** | from launch to an open window |
| **3.4 s** | to create and start Bitcoin Core, two LND nodes and a Core Lightning node |
| **1.6 s** | to start that network again |
| **92 MB** | of memory for the app, web view included |
| **6.5 MB** | disk image |

<sub>Medians on an Apple M4 with 16 GB, macOS 27.2: ten app launches in a row with no networks, and
three networks with their images already downloaded. Containers use memory of their own.</sub>

## Features

- **Drag and drop.** Drop nodes onto the canvas, and drag between two of them to open a channel.
- **Everyday actions.** Mine, deposit, create and pay invoices, open and close channels.
- **Test on a real phone.** Give a node a temporary public address, then scan its QR code in a wallet.
- **Tor.** Give LND and Core Lightning nodes an onion address, for wallets and for other nodes.
- **Terminals and logs.** `lncli`, `lightning-cli` and `bitcoin-cli` are ready to use in every node.
- **Any published version.** Pick any tag of the official images, for all new nodes or just one.
- **Nothing left behind.** Quitting the app stops every network cleanly. Your data stays.
- **Per-node control.** Start, stop, restart, rename and configure nodes without losing their data.
- **Scriptable.** Every command prints JSON with `--json`, and networks are plain TOML files.

| Implementation | Status |
| --- | --- |
| Bitcoin Core, LND, Core Lightning | Supported |
| LDK Server | Command line only for now |
| Lightning Terminal with LNC, LNDhub | Planned |

## Compared with Polar

Polar is mature and does more. Boltyard is new, and focuses on being small, quick and scriptable.

| | Boltyard | Polar 4.0 |
| --- | --- | --- |
| Download, macOS on Apple silicon | 6.5 MB | 94 MB |
| Built with | Tauri 2, Rust | Electron 13 |
| Bitcoin Core, LND, Core Lightning | Yes | Yes |
| Eclair, Lightning Terminal, Taproot Assets | No | Yes |
| LDK Server | Command line | No |
| Node images | Official, any published tag | Polar's own, a list per release, or custom |
| Public address for testing on a phone | Built in | No |
| Tor for LND and Core Lightning | Built in | Not built in |
| Command line | Yes | No |
| Control by AI agents | Through the command line | MCP server |
| Node ports open to | This computer only | All network interfaces |
| Export and import | Network file, without node data | Yes |
| Payment simulations | No | Yes |
| Tested on | macOS | macOS, Linux, Windows |
| Ready-made downloads | Not yet, build from source | Yes |

<sub>Checked in December 2026 against Polar 4.0.0 and its source code. Corrections are welcome.</sub>

## Get started

You need [Docker](https://docs.docker.com/get-docker/), [Rust](https://rustup.rs) 1.90 or newer,
Node.js and [pnpm](https://pnpm.io).

```bash
pnpm install
pnpm --dir apps/desktop tauri build --bundles app   # macOS: target/release/bundle/macos/Boltyard.app
```

Use `pnpm --dir apps/desktop tauri dev` to run it while you change it.

### Command line

```bash
cargo install --path crates/cli

boltyard new demo --lnd 2 --cln 1       # alice, bob and carol
boltyard up demo
boltyard fund demo alice
boltyard open demo alice bob
boltyard invoice demo bob 5000
boltyard pay demo alice <invoice>
boltyard tunnel demo alice              # a link for a phone wallet
boltyard tor demo alice                 # the same over Tor, and an address for peers
```

`boltyard help` lists the rest.

<details>
<summary>Using LDK Server</summary>

It has no published image, so build one before using `--ldk`:

```bash
docker build -t boltyard/ldk-server:e355309 images/ldk-server
```

</details>

## Testing on a phone

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/phone-dark.png">
  <img alt="The Connect tab of a node, with a QR code for a wallet and its onion addresses" src="docs/phone-light.png">
</picture>

Choose **Open tunnel** in a node's menu, wait about half a minute, then scan the QR code in its
**Connect** tab. The link works in wallets that accept LND Connect or CLNRest links, such as Zeus.

- Tunnels go through Cloudflare. No account is needed, but
  [its terms](https://www.cloudflare.com/website-terms/) apply and it can read the traffic.
- Anyone with the link controls that node. The address changes each time a tunnel opens.
- A tunnel closes with its node or network, and when you quit the app.
- Only the REST API is reachable. Bitcoin Core gets no tunnel, because its password is the same in
  every installation.

## Tor

Choose **Turn on Tor** in the **Connect** tab of an LND or Core Lightning node, or set `tor = true` in
the network file. The node restarts with:

- **An onion address for peers**, which it registers and announces itself, as it would in production.
- **An onion address for its REST API**, with a QR code for wallets that support Tor, such as Zeus.
- **A SOCKS proxy on your computer**, so your own software can reach onion addresses too.

Addresses are kept with the node's data, so they stay the same after a restart or a rename. New ones
take up to a minute or so to work. Only connections to onion addresses use Tor: nodes of one network
still reach each other directly, so this tests Tor support and does not make a node anonymous.

Each node gets a Tor process of its own, which uses about 60 MB of memory. Its image is built on your
computer from Alpine Linux and its `tor` package the first time you need it.

## Configuration

Networks are TOML files in `~/.boltyard/networks`. Set `BOLTYARD_HOME` to use another folder.

```toml
name = "demo"

[[node]]
name = "bitcoind"
kind = "bitcoind"

[[node]]
name = "alice"
kind = "lnd"
version = "v0.22.0-beta"        # a tag of the official image
tor = true                      # LND and Core Lightning only
args = ["--debuglevel=debug"]   # added to the command line
```

Nodes also accept `env`, and `image` to run a build of your own. Changes apply the next time the node
starts. Default versions are in `~/.boltyard/settings.toml`.

## Development

| Path | Responsibility |
| --- | --- |
| `crates/core` | Network files, node traits and errors. Knows nothing about Docker or HTTP |
| `crates/runtime` | Docker. Container labels are the only record of what is running |
| `crates/adapters` | One driver per implementation |
| `crates/engine` | Everything a client can do |
| `crates/cli`, `apps/desktop` | Thin clients. Behaviour belongs in the engine |

To add an implementation, write a `Driver` in `crates/adapters`, add its `NodeKind`, and add it to
`crates/engine/tests/contract.rs`.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                                        # also regenerates the TypeScript types
cargo test -p boltyard-engine --test shutdown -- --ignored
cargo test -p boltyard-engine --test contract -- --ignored    # real nodes, needs Docker
cargo test -p boltyard-engine --test tunnel -- --ignored      # opens public tunnels
cargo test -p boltyard-engine --test tor -- --ignored         # uses the real Tor network
pnpm --dir apps/desktop check && pnpm --dir apps/desktop test
```

CI runs these on every pull request, except the tunnel and Tor tests, which run weekly because they
depend on outside services, and LDK Server, which has no published image. It also builds the macOS app.

`pnpm --dir apps/desktop dev` serves the interface with sample data in a browser. Add `?nodes=100` for
a big network.

## Known limits

- When LND closes a channel that Core Lightning opened, the two stall. Close it from the Core Lightning
  side, as the app always does.
- Core Lightning's gRPC needs client certificates, which the app does not show yet. REST works.
- Moving a node to an older version can fail, because nodes upgrade their database.
- LDK Server accepts about 25% of an announced channel's capacity in flight. A larger payment from LND
  hangs for over a minute, then fails as "incorrect payment details".
- Nodes learn about each other's channels a few seconds after they open, so a routed payment sent
  immediately can fail.

## License

[MIT](LICENSE)
