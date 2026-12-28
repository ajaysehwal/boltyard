<div align="center">

<img alt="" src="apps/desktop/src-tauri/icons/128x128@2x.png" width="112">

# Boltyard

[![CI](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml/badge.svg)](https://github.com/ajaysehwal/boltyard/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

</div>

**Lightweight, fast Lightning networks for local development and testing.** Boltyard runs real Bitcoin
Core, LND, Core Lightning and Lightning Terminal nodes in Docker on regtest, and controls them from a
desktop app or a scriptable command line. LDK Server nodes run on the public Mutinynet too. It is a modern alternative to [Polar](https://github.com/jamaljsr/polar),
built with Rust and Tauri.

<img alt="A network of three Lightning nodes and Bitcoin Core, next to the ways to connect to one of the nodes" src="docs/overview.webp">

[Features](#features) · [Performance](#performance) · [Install](#install) · [Command line](#command-line) ·
[Configuration](#configuration) · [Remote access](#remote-access) · [Architecture](#architecture) ·
[Comparison](#comparison-with-polar) · [Contributing](CONTRIBUTING.md)

## Features

- **Visual editor.** Drop nodes onto a canvas and drag between them to open channels.
- **Channels on the canvas.** Each has a connection of its own. Point at one for its balance, or right-click it to pay or close.
- **Node operations.** Mine, fund, invoice, pay, and open or close channels, on any implementation.
- **Automatic mining.** Get a new block every 30 seconds, every 5 minutes, or at any interval of your own.
- **Automatic payments.** Let nodes pay each other at an interval, with random amounts, to give your software live traffic.
- **Live statistics.** See payments, failures and routing fees as they happen, and the processor and memory use of every node.
- **Hold invoices.** Keep a payment waiting on an LND or Lightning Terminal node, then settle it or send it back.
- **Payment routes.** See the way a payment went on the canvas, hop by hop, with amounts and fees.
- **Failed payments.** See why a payment failed in plain words, and the channel where it stopped.
- **Terminals and logs.** `lncli`, `litcli`, `lightning-cli` and `bitcoin-cli` work in every node without setup.
- **Any version.** Run any published tag of the official images, or an image of your own, per node.
- **Remote access.** Reach a node from a phone through a Cloudflare tunnel or a Tor onion service.
- **Lightning Terminal.** Open its web interface from the app, next to the password it asks for.
- **Lightning Node Connect.** Pair apps with a node by a phrase, and revoke each one on its own.
- **Templates.** Start with a ready-made network that has money and open channels, such as a shop with customers.
- **Snapshots.** Save a whole network, with its channels and balances, and go back to it for every test.
- **Export and import.** Move a whole network to another computer as one file, bring one over from Polar, or duplicate it.
- **Mutinynet.** Run LDK Server nodes on a public test network, with their seed phrases and real peers.
- **Persistent.** Wallets, channels and host ports survive restarts, renames and version changes.
- **Clean exit.** Quitting the app shuts down every network and keeps its data.
- **Scriptable.** Networks are TOML files, and every command can print JSON.

| Implementation | Desktop app | Command line | Ports |
| --- | --- | --- | --- |
| Bitcoin Core | Yes | Yes | RPC `18443`, ZMQ `28334` `28335` |
| LND | Yes | Yes | P2P `9735`, REST `8080`, gRPC `10009` |
| Core Lightning | Yes | Yes | P2P `9735`, REST `3010`, gRPC `9736` |
| Lightning Terminal | Yes | Yes | The ports of LND, web `8443` (HTTPS) and `8444` (HTTP) |
| LDK Server | On Mutinynet | Yes | P2P `9735`, gRPC `3536` |
| LNDhub | Planned | Planned | |

Each port is published on `127.0.0.1` under the same number, or the next free one: the first LND node
gets `8080` for REST and the second `8081`. A node keeps its ports, also while it is stopped. If another
program uses one by the time the node starts, only that port moves, and Boltyard tells you.

The **Connect** tab of a node shows its addresses with everything your own software needs to log in. For Core
Lightning, gRPC takes the CA certificate, the client certificate and the client key, and REST takes the same CA
certificate and the rune. Use `localhost` there, because its certificates are not valid for `127.0.0.1`.

<img alt="The Connect tab of a Core Lightning node, with its rune, certificates and client key" src="docs/connect-cln.webp" height="480">

### A closer look

**Follow a payment.** Pick a payment to see its route, and what each channel on the way carried. One that
failed is shown in red, up to the channel where it stopped.

<img alt="A payment of 80,000 sat from alice through carol to bob, highlighted on the canvas, next to carol's latest payments" src="docs/payment-route.webp">

**Work in a node's terminal.** Several can stay open below the canvas, one tab each.

<img alt="The output of lightning-cli getinfo in carol's terminal, below the network" src="docs/terminal.webp">

**Watch the traffic.** Statistics count every payment between the nodes, and show what each node uses.

<img alt="Paid and failed payments over the last 3 minutes, and the numbers of every node, below the network" src="docs/statistics.webp">

**Do more from a node.** Right-click one for its actions, or open its panel for addresses, credentials, a tunnel and Tor.

<p>
  <img alt="The menu of a node, with actions such as Create invoice, Open terminal and Restart" src="docs/node-menu.webp" height="440">
  <img alt="The Connect tab of a node, with its addresses and credentials" src="docs/connect.webp" height="440">
</p>

## Performance

| Measurement | Result |
| --- | --- |
| App launch to an open window | 0.27 s |
| Create and start Bitcoin Core, two LND nodes and one Core Lightning node | 3.4 s |
| Start the same network again | 1.6 s |
| App memory, web view included | 92 MB |
| Disk image | 6.8 MB |

<sub>Medians on an Apple M4 with 16 GB and macOS 27.2: ten launches with no networks, and three
networks with their images already downloaded. Containers use memory of their own.</sub>

## Install

Boltyard needs a Mac with Apple silicon (M1 or newer), macOS 14.5 or newer, and
[Docker](https://docs.docker.com/get-docker/). Get it from
[Releases](https://github.com/ajaysehwal/boltyard/releases).

| Download | For |
| --- | --- |
| `Boltyard-<version>.dmg` | Installing the app |
| `Boltyard-<version>-macos.zip` | The app without a disk image |
| `boltyard-cli-<version>-macos.tar.gz` | The `boltyard` command |

Open the disk image and drag Boltyard to Applications.

**The first time, macOS says that it cannot verify Boltyard**, because Apple has not notarized it. Choose
Done, then open System Settings > Privacy & Security and choose **Open Anyway**. The same goes for the
command line. To check a download first, compare the output of `shasum -a 256 <file>` with `SHA256SUMS` in
the release.

Boltyard never collects data and does not look for updates by itself. To look for one, open Settings and
choose **Check for updates**, which asks GitHub for the latest version. Installing it over the old one keeps
your networks.

### Build from source

You also need [Rust](https://rustup.rs) 1.90 or newer, Node.js and [pnpm](https://pnpm.io).

```bash
git clone https://github.com/ajaysehwal/boltyard.git
cd boltyard
pnpm install
pnpm --dir apps/desktop tauri build --bundles app   # target/release/bundle/macos/Boltyard.app
cargo install --path crates/cli                     # the boltyard command
```

## Command line

The app and the command line share the same networks, so you can switch between them at any time.

```bash
boltyard new demo --lnd 2 --cln 1       # alice and bob run LND, carol runs Core Lightning
boltyard up demo                        # returns once every node is usable
boltyard fund demo alice
boltyard open demo alice bob
boltyard invoice demo bob 5000
boltyard pay demo alice <invoice>
boltyard invoice demo bob 5000 --hold   # then hold-ls, settle or cancel
boltyard payments demo                  # the latest payments, their routes, and why some failed
boltyard status demo --json
```

`boltyard help` lists every command.

### Lightning Terminal

A Lightning Terminal node is an LND node with Lightning Labs' web interface and Taproot Assets, all in one
container. Everything that works with LND works with it too.

```bash
boltyard new demo --lnd 1 --litd 1      # or: boltyard add-node demo litd
boltyard up demo
boltyard web demo bob                   # the address and the password of its web interface
```

In the app, the **Connect** tab shows both, with a button that opens the page in your browser. `litcli`,
`lncli` and `tapcli` work in the node's terminal. Loop and Pool are off, because they need servers that do
not exist on regtest.

### Automatic mining

In the app, open the menu next to **Mine block** and pick an interval. The toolbar counts down to the next block
while it is on. It is saved with the network and pauses while the network is stopped or the app is closed.

The command line mines for as long as the command runs, for example in the background of a test:

```bash
boltyard mine demo --every 30s          # or 5m, or 1h, until Ctrl+C
```

Payments on hold end when enough blocks have passed, and short intervals get there sooner.

### Automatic payments

In the app, open **Payments** in the toolbar and choose who pays, who is paid, the amounts and the time between
payments. Each payment is a real invoice between two random nodes of your choice. Channels light up when their
balance moves, and settings can be changed at any time.

- **Paid, skipped and failed** are counted. A payment is skipped if it cannot work right now, for example because
  a channel has run dry or a node is stopped. Failed ones show why.
- There is one payment at a time in each network, so this gives steady traffic, not a load test.
- The settings are saved with the network. Payments pause while the network is stopped or the app is closed.

The command line sends payments for as long as the command runs, and saves nothing:

```bash
boltyard simulate demo --every 1s --min 1000 --max 50000
boltyard simulate demo --from alice --to bob --count 100 --json   # for CI
```

With `--count`, it stops after that many tries. It fails if any payment failed, or if none could be made.

### Live statistics

The chart button in the toolbar opens **Statistics** below the canvas. It shows payments that were paid and
failed, the amount sent and the routing fees, with a chart of the last 3 minutes, 15 minutes or hour. Every
node has its own numbers next to it, with the processor and memory use of its container.

- **Every payment between the nodes counts**, also those your own software makes.
- **Counting starts when you first open it**, and goes on until the app is closed, also while the panel is closed.
  The button next to the times starts over from zero.
- **Nothing is saved or sent anywhere.** The numbers come from your own nodes and Docker.

On the command line, they are counted for as long as the command runs:

```bash
boltyard stats demo                     # until Ctrl+C
boltyard stats demo --for 1m --json     # for scripts, prints the numbers at the end
```

### Templates

A template is a ready-made network. Its nodes have money and open channels, and payments work as soon as it
is ready:

```bash
boltyard templates                      # what there is
boltyard new checkout --template shop
```

| Template         | Setup                                                    | For                                   |
| ---------------- | -------------------------------------------------------- | ------------------------------------- |
| `first-payment`  | 2 nodes, 1 channel                                       | Invoices and payments                 |
| `routed-payment` | 3 nodes in a line                                        | Fees, routes and hold invoices        |
| `mixed`          | 2 LND and 2 Core Lightning nodes in a ring               | Software that has to work with both   |
| `shop`           | 3 customers, a hub and a shop                            | Checkouts and refunds                 |
| `split-payment`  | 2 routes, each too small for a large payment             | Payments in parts                     |
| `no-liquidity`   | 3 nodes, the one in the middle has nothing to pass on    | Payments that fail                    |
| `large`          | 8 nodes, 12 channels                                     | Pathfinding and the graph             |

In the app, **New network** shows the same templates. Nodes can be renamed, removed or added before it is
created.

Every network is built from scratch on this computer with keys of its own. Templates are small text files in
[crates/engine/templates](crates/engine/templates).

### Snapshots

A snapshot saves a whole network under a name, so that every test can start from the same wallets, channels
and balances:

```bash
boltyard snapshot demo funded
boltyard restore demo funded --yes      # as often as needed
boltyard snapshots demo                 # names, dates and sizes
```

In the app, right-click a network and choose **Save snapshot** or **Snapshots**. The app also saves where the
nodes are on the canvas, and offers to save the current state before a restore.

- Saving and restoring stop running nodes for a moment and start them again, which takes a few seconds.
- A restore brings back every node, also its version and settings. If it cannot copy the data, the network
  stays as it is and keeps running.
- The block height can be one higher afterwards, because every start mines a block.
- Apps that were revoked in Lightning Node Connect after the snapshot can connect again.
- Snapshots contain private keys. They stay on this computer and are deleted with their network. One of a
  small network takes about 20 MB.

### Export, import and duplicate

An export is one file with a whole network: its nodes, wallets, channels and balances. It can be imported
under any name, on this computer or another one:

```bash
boltyard export demo                    # writes demo.boltyard.zip
boltyard import demo.boltyard.zip --name demo-again
boltyard duplicate demo experiment      # the same, without a file
```

In the app, right-click a network and choose **Export** or **Duplicate**. The import button is next to
**New network**. Both the app and `boltyard import <file> --check` show what is in a file before importing it.

- **An export contains the private keys of every node.** Share it only with people who may use them.
- Exporting and duplicating stop running nodes for a moment and start them again.
- A network and its copy have the same keys, so only one of the two can run at a time. Running both could
  make their nodes close channels over the difference.
- An import never replaces a network, and nothing is left of one that fails or is cancelled. Tor and Lightning
  Node Connect are off afterwards, until you turn them on. Apps paired with the original are left out,
  so that they cannot use the copy.
- Files from others can choose Docker images and arguments for their nodes. The import points that out, so look
  at it before you start such a network.
- Snapshots are not part of an export.

#### From Polar

Stop the network in Polar, export it there, and import the `.polar.zip` file.

| Comes across | Stays behind |
| --- | --- |
| Bitcoin Core, LND and Core Lightning nodes, with their wallets, keys and names | Eclair, Lightning Terminal, Taproot Assets and btcd nodes |
| The blockchain, channels, balances and payment history | Other Bitcoin Core nodes than the first |
| Where the nodes are on the canvas, and automatic mining | Custom images, start commands and payment simulations |

- Nodes run the same version from the official images. Versions before Bitcoin Core 27.0, LND 0.18.0 and Core
  Lightning 24.11.1 move up to those, and Core Lightning 25.12 to 25.12.1, because it cannot spend its coins.
- Channels to a node that stays behind are still listed, but do not work.
- Certificates are new, so copy them again into apps that use them. Macaroons and runes stay the same.
- Do not run the network in Polar and in Boltyard at the same time.

### Mutinynet

[Mutinynet](https://mutinynet.com) is a public test network with a new block every 30 seconds. Its coins are
worth nothing, but its peers, fees and waiting times are real. A network runs either on regtest or on
Mutinynet, from its creation on, and the two never touch each other:

```bash
boltyard new public --mutinynet --ldk 2
boltyard up public
boltyard address public alice           # send coins to it, for instance from faucet.mutinynet.com
boltyard open public alice bob 100000   # or to any other node: <pubkey>@<host>:<port>
boltyard status public                  # the channel is pending for a few blocks
boltyard seed public alice              # 24 words
```

In the app, choose **Mutinynet** under **New network**. A node's **Info** tab shows its seed phrase, and
**Deposit on-chain** an address and a button to the faucet.

<img alt="Two LDK nodes on Mutinynet with a channel that is still opening, next to the seed phrase of alice" src="docs/mutinynet.webp">

<p>
  <img alt="The dialog for a new Mutinynet network, which says who sees your IP address" src="docs/mutinynet-new.webp" height="400">
  <img alt="A deposit address of alice with its QR code" src="docs/mutinynet-deposit.webp" height="400">
</p>

- Only LDK Server runs on it so far. It asks `mutinynet.com` for blocks, so there is no chain to download, and
  a node uses about 6 MB of memory.
- **`mutinynet.com` sees your IP address and the on-chain addresses of your nodes.** Nodes elsewhere that you
  open channels to see your IP address too.
- A seed phrase restores on-chain coins, but not channels. Deleting a node deletes its seed phrase.
- Balances are up to two minutes behind, because LDK Server looks for new coins only that often.
- Channels are not announced, because nobody outside can reach a node on your computer. Your nodes can still
  pay anyone they find a route to, and be paid through the channels they have.
- Nobody can mine or give coins away on demand, so mining, deposits from Boltyard, automatic payments, templates,
  snapshots and copies stay on regtest.

LDK Server has no published image, so Boltyard builds one from a pinned commit when it is first needed. That
takes about 5 minutes, and only once.

## Configuration

Networks are stored in `~/.boltyard/networks`, and default versions in `~/.boltyard/settings.toml`.
`~/.boltyard/snapshots` describes snapshots, whose data is in Docker volumes.
`~/.boltyard/seen` holds what nodes last reported, so that channels stay visible while nodes are stopped.
Set `BOLTYARD_HOME` to use another folder. Changes apply the next time a node starts.

```toml
name = "demo"
# chain = "mutinynet"   # regtest if left out
mine_every = 30   # seconds, optional

[payments]        # automatic payments, optional
every = 5         # seconds
min_sat = 1000
max_sat = 50000
from = ["alice"]  # every Lightning node if left out, and the same for `to`

[[node]]
name = "bitcoind"
kind = "bitcoind"

[[node]]
name = "alice"
kind = "lnd"
version = "v0.22.0-beta"
tor = true
args = ["--debuglevel=debug"]
```

| Key | Meaning |
| --- | --- |
| `kind` | `bitcoind`, `lnd`, `cln`, `litd` or `ldk-server` |
| `version` | Tag of the official image |
| `image` | Full image name, to run a build of your own instead |
| `command` | The node's whole startup command, if it has its own |
| `args` | Arguments added to that command |
| `env` | Environment variables |
| `tor` | Whether the node uses Tor. Not for `bitcoind` and `ldk-server` |
| `lnc` | Whether apps can use Lightning Node Connect. LND only, because it is always on in Lightning Terminal |

### Startup commands

The **Config** tab of a node shows the whole command it starts with. Change any option, delete its line to turn
it off, or add more.

<img alt="The Config tab of alice with its startup command, one option per line" src="docs/startup-command.webp">

The same from a terminal:

```bash
boltyard command demo alice                    # print the command
boltyard command demo alice --from lnd.txt     # use the one in this file
boltyard command demo alice --reset
```

- `{{name}}` stands for the node, `{{backendName}}` for Bitcoin Core, and `{{rpcUser}}` and `{{rpcPass}}` for its
  login. Polar uses the same names, so LND commands can be copied from there.
- Quote values with spaces, such as `--alias="my node"`. Lines that start with `#` are left out.
- Boltyard refuses a command without the ports and logins it needs to use the node. When the node itself refuses
  one, Boltyard shows its message. Wallets and channels stay.
- A node with its own command does not get later changes to Boltyard's defaults, until you reset it.

## Remote access

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/phone-dark.png">
  <img alt="The Connect tab of a node, with a QR code for a wallet and its onion addresses" src="docs/phone-light.png">
</picture>

A node's **Connect** tab shows a QR code for wallets that accept LND Connect or CLNRest links, such as
Zeus. **Anyone with that link controls the node.**

| | Tunnel | Tor |
| --- | --- | --- |
| Command | `boltyard tunnel demo alice` | `boltyard tor demo alice` |
| Reaches | REST | REST and P2P |
| Address | New each time | Kept with the node's data |
| Lasts | Until the node stops | Until turned off |
| Traffic can be read by | Cloudflare | Nobody in between |
| Wallet needs | Nothing special | Tor support |

**Tunnels** need no account, but [Cloudflare's terms](https://www.cloudflare.com/website-terms/) apply.

**Tor** also gives the node a SOCKS proxy on `127.0.0.1`, so your own software can reach onion
addresses. The node registers its P2P address itself, as it would in production. A new address takes
about a minute to work, and each node's Tor process uses about 60 MB of memory. Nodes of one network
still connect to each other directly, so this tests Tor support but does not make a node anonymous.

### Lightning Node Connect

Apps built with [`lnc-web`](https://github.com/lightninglabs/lnc-web) connect to an LND or Lightning
Terminal node with a pairing phrase instead of an address, a certificate and a macaroon. The **Connect** tab lists the sessions
of a node, also those that have ended, and creates and revokes them. So does the command line:

```sh
boltyard lnc-add demo alice --label "My app" --admin
boltyard lnc-ls demo alice --all
boltyard lnc-revoke demo alice <id>
```

- Each phrase works for one app, which has to use it within 10 minutes. Without `--admin`, the app can
  only read.
- Apps and nodes meet at a mailbox server, which passes on encrypted messages. That is Lightning Labs'
  `mailbox.terminal.lightning.today:443`, so both sides need internet access. To use another, add
  `--mailbox host:port`. Browsers only accept one with a trusted certificate.
- For an LND node, Lightning Terminal runs next to it and uses about 30 MB of memory. Its image, about
  300 MB, is downloaded the first time. Turning this on or off restarts the node.
- Lightning Terminal nodes have this built in, so there is nothing to turn on.

## Architecture

```mermaid
flowchart LR
  app["Desktop app<br/>Tauri, React"] --> engine
  cli["Command line"] --> engine
  engine["Engine<br/>networks, channels, payments"] --> adapters["Adapters<br/>one driver per implementation"]
  engine --> runtime["Runtime<br/>containers, volumes, ports"]
  runtime --> docker[("Docker")]
  adapters -- "RPC and REST on 127.0.0.1" --> docker
```

- **No daemon and no database.** Container labels are the only record of what is running, so the state
  can never disagree with Docker.
- **Containers are disposable.** Each node's data is in a Docker volume. Changing a setting replaces
  the container and keeps the volume.
- **Clean shutdown.** Lightning nodes stop before Bitcoin Core and get up to 60 seconds to write their
  data.
- **One contract.** Every implementation passes the
  [same tests](crates/engine/tests/contract.rs) against real nodes.

## Comparison with Polar

Polar is mature and does more. Boltyard focuses on being small, quick and scriptable.

| | Boltyard | Polar 4.0 |
| --- | --- | --- |
| Download, macOS on Apple silicon | 6.8 MB | 94 MB |
| Built with | Tauri 2, Rust | Electron 13 |
| Bitcoin Core, LND, Core Lightning | Yes | Yes |
| Lightning Terminal | Yes | Yes |
| Taproot Assets | In the terminal of a Lightning Terminal node | Yes |
| Eclair | No | Yes |
| LDK Server | On Mutinynet, and on regtest in the command line | No |
| Public test network | Mutinynet, with LDK Server | No |
| Node images | Official, any published tag | Polar's own, a list per release, or custom |
| Public address for a phone | Built in | No |
| Tor for Lightning nodes | Built in | Not built in |
| Command line | Yes | No |
| Control by AI agents | Through the command line | MCP server |
| Node ports open to | This computer only | All network interfaces |
| Export and import | Yes, also from Polar | Yes |
| Payment simulations | Yes, one payment at a time | Yes |
| Tested on | macOS | macOS, Linux, Windows |
| Ready-made downloads | macOS on Apple silicon | macOS, Linux, Windows |

<sub>Checked in December 2026 against Polar 4.0.0 and its source code. Corrections are welcome.</sub>

## Known limits

- **Closing channels between LND and Core Lightning.** When LND closes a channel that Core Lightning
  opened, the two stall. Close it from the Core Lightning side, as the app always does.
- **Hold invoices.** Only LND and Lightning Terminal nodes can create them, because Core Lightning needs a
  plugin that its image does not include. Any node can pay them. Those created by other software can only
  be cancelled here.
- **Payment routes.** LND reports payments it passed on up to 15 seconds later, so a route can appear in
  steps. Routes need every node on the way to be running. LDK Server does not say which way its payments went,
  why they failed, or who got them. The receiver is shown if it is another LDK Server node of the same network.
- **Failed payments.** Core Lightning does not keep the reason, so Boltyard saves it for payments made with
  it. For those made by other software, and for BOLT 12 offers, only what the nodes on the way report is
  shown. LND and Lightning Terminal nodes that have been running since before an update to this version
  need a restart to keep the whole route.
- **Payments that LND splits.** If some parts arrive and others fail, the receiver holds the ones that arrived
  for two minutes, so it takes that long until the payment fails.
- **Automatic payments.** They are part of a node's latest payments, so many of them push yours out of that list.
- **Statistics.** LND reports payments it passed on up to 15 seconds later, so **Routed** and **Earned** follow
  behind. Payments that LDK Server passed on are not counted. If a node sends thousands of payments within seconds,
  some may be missing, and the panel says so. 900 payments in 8 seconds were all counted.
  Payments that would have to be split over several channels are skipped.
- **Older Lightning Terminal.** Versions with an LND that does not know Bitcoin Core 31 yet, such as
  `v0.13.0-alpha`, stop at once. Pick an older Bitcoin Core for them, just as for that LND by itself.
- **Downgrades.** Moving a node to an older version can fail, because nodes upgrade their database.
- **Payments right after opening a channel.** Nodes learn about each other's channels a few seconds
  later, so a routed payment sent at once can fail.
- **Large payments to LDK Server.** It accepts about 25% of an announced channel's capacity in flight.
  A larger payment from LND hangs for over a minute, then fails as "incorrect payment details".

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the setup, the structure of the code and the tests.

## License

[MIT](LICENSE)
