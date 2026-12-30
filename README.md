<div align="center">

<img alt="" src="apps/desktop/src-tauri/icons/128x128@2x.png" width="88">

# Boltyard

**Build and test Lightning networks locally.**

[![CI](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml/badge.svg)](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/ajaysehwal/boltyard)](https://github.com/ajaysehwal/boltyard/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Install](#install) · [First payment](#first-payment) · [Features](#features) · [Guides](#guides) · [Contribute](CONTRIBUTING.md)

</div>

Boltyard runs Bitcoin Core, LND, Core Lightning, Eclair and Lightning Terminal in Docker on **regtest**.
Start with funded nodes and open channels, send a payment, then follow it hop by hop.
The desktop app and CLI share the same networks, so you can inspect a test run on the canvas.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/overview-light.webp">
  <img alt="The Boltyard app: a payment from Alice to Dave splits through Bob and Carol, with every step shown on the canvas and in the list of payments" src="docs/overview-dark.webp">
</picture>

## Install

Start [Docker](https://docs.docker.com/get-docker/) and check that `docker ps` works in your terminal.
Choose the desktop app, the `boltyard` CLI, or both.

| Platform | Get Boltyard |
| --- | --- |
| macOS 14.5+ on Apple silicon | [Download the app or CLI](https://github.com/ajaysehwal/boltyard/releases/latest) · [First launch](docs/install.md#macos) |
| Linux on x86_64 or ARM64 | [Download the app or CLI](https://github.com/ajaysehwal/boltyard/releases/latest) · [Install a package](docs/install.md#linux) |

This README follows `main`. Check the [release notes](https://github.com/ajaysehwal/boltyard/releases)
for the features in your download.

## First payment

Use the **First payment** template to send 5,000 test sats from Alice to Bob.
The first run downloads Docker images. No real bitcoin is needed.

### Desktop

1. Choose **New network → First payment**, keep the default nodes and select **Create network**.
2. Once the network is ready, select **bob → Actions → Create invoice**. Enter `5000` sats, create the invoice and copy it.
3. Select **alice → Actions → Pay invoice**, paste the invoice and choose **Pay**.
4. Open Alice’s **Payments** tab and select the payment to see its route on the canvas.

### Command line

Use an unused network name. The template starts the nodes, funds them and opens the channel.

```bash
boltyard new demo --template first-payment
invoice=$(boltyard invoice demo bob 5000)
boltyard pay demo alice "$invoice"
boltyard payments demo
```

Look for a payment from `alice` to `bob`. Run `boltyard down demo` to stop the network and
`boltyard up demo` to resume it with the same wallets and channels.

## Features

**Build a network**

- [x] Start from [seven templates](docs/networks.md#templates) or drag between nodes to open channels.
- [x] Mix Lightning implementations and [choose versions, images and startup commands](docs/configuration.md).
- [x] [Import a Polar network](docs/networks.md#from-polar) or duplicate an existing setup.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/templates-light.webp">
  <img alt="The New network window with seven templates, such as First payment, Shop and Split payment, and an empty network" src="docs/templates-dark.webp">
</picture>

Drag a node onto the canvas to add it to a running network:

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/add-nodes-light.webp">
  <img alt="Cards for LND, Core Lightning, Eclair and Lightning Terminal above a network on the canvas" src="docs/add-nodes-dark.webp">
</picture>

**Test payments**

- [x] Create invoices, settle or cancel hold invoices, and try [BOLT 12 offers](docs/payments.md#bolt-12-offers) on supported nodes.
- [x] [Mine blocks and send payments automatically](docs/payments.md#automatic-mining).
- [x] Inspect routes, fees and failures alongside [live node statistics](docs/payments.md#live-statistics).
- [x] [Save and restore snapshots](docs/networks.md#snapshots) to repeat a test from the same starting point.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/split-payment-light.gif">
  <img alt="Picking payments from Alice's list: the canvas shows the way each one went, first split through Bob and Carol, then only through Carol" src="docs/split-payment-dark.gif">
</picture>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/live-statistics-light.webp">
  <img alt="Live statistics: a chart of paid and failed payments, and what each node sent, received, routed and earned" src="docs/live-statistics-dark.webp">
</picture>

**Connect your software**

- [x] [Copy API credentials](docs/connections.md), open a node terminal or follow its logs.
- [x] [Connect a phone](docs/connections.md#remote-access) over Tor, a Cloudflare tunnel or Lightning Node Connect.
- [x] Run a [Cashu mint](docs/connections.md#cashu-mints) on an LND or Core Lightning node.
- [x] Give wallets [LNDhub accounts](docs/connections.md#lndhub-accounts) on an LND node.
- [x] Script networks with [TOML](docs/configuration.md) and [JSON output](docs/networks.md#command-line).

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/services-light.webp">
  <img alt="Two tabs of a node: Services, with a Cashu mint, LNDhub accounts and Tor, and Connect, with addresses, a macaroon and wallet links" src="docs/services-dark.webp">
</picture>

## Guides

| I want to… | Start here |
| --- | --- |
| Install, update or build Boltyard | [Installation](docs/install.md) |
| Create, save or move networks | [Networks and CLI](docs/networks.md) |
| Reproduce a failed payment or simulate traffic | [Payments and statistics](docs/payments.md) |
| Connect a wallet or find a node’s ports | [Connections and remote access](docs/connections.md) |
| Configure a node, or try Eclair or LDK Server | [Configuration](docs/configuration.md) |
| Diagnose a problem | [Troubleshooting and known limits](docs/troubleshooting.md) |
| Evaluate Boltyard | [Performance and Polar comparison](docs/comparison.md) |

> [!WARNING]
> Network exports and snapshots contain private keys. Keep them private and remove credentials
> from screenshots and logs before [reporting a bug](https://github.com/ajaysehwal/boltyard/issues/new).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for setup, the architecture, tests and pull request guidelines.
Boltyard is available under the [MIT license](LICENSE).
