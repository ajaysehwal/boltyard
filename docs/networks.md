[Boltyard](../README.md) / [Guides](../README.md#guides)

# Create and manage networks

Use a template for a repeatable test or build a network one channel at a time.

![Boltyard network canvas and node details](overview.webp)

## Command line

Choose a fresh name for each example. A custom network needs an explicit `up`.
This example connects Alice to Bob and leaves Carol available for another channel.

```bash
boltyard new demo --lnd 2 --cln 1
boltyard up demo
boltyard fund demo alice
boltyard open demo alice bob
invoice=$(boltyard invoice demo bob 5000)
boltyard pay demo alice "$invoice"
boltyard payments demo
boltyard status demo --json
```

Run `boltyard help` for all commands. Use `boltyard down demo` to stop the nodes and
`boltyard up demo` to restart them. Quitting the desktop app stops networks and preserves node data.

## Templates

A template is a ready-made network. Creating one starts the nodes, funds wallets and opens channels automatically.

```bash
boltyard templates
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
[crates/engine/templates](../crates/engine/templates).

## Inspect a node

Right-click a node to open its terminal or view logs. Each terminal has its own tab below
the canvas. Try `lightning-cli getinfo` on Carol or `lncli getinfo` on Alice.

<img alt="The output of lightning-cli getinfo in carol's terminal, below the network" src="terminal.webp">

<p>
  <img alt="The menu of a node, with actions such as Create invoice, Open terminal and Restart" src="node-menu.webp" height="440">
  <img alt="The Connect tab of a node, with its addresses and a read-only macaroon" src="connect.webp" height="440">
</p>

## Keyboard shortcuts

| macOS | Linux | What it does |
| --- | --- | --- |
| ⌘K | Ctrl+K | Search all commands |
| ⌘B | Ctrl+B | Show or hide the sidebar |
| ⌘R | Ctrl+R | Refresh |
| ⌘, | Ctrl+, | Open or close the settings |

On Linux, these keys go to the shell while a terminal has the focus.

<picture>
<source media="(prefers-color-scheme: light)" srcset="shortcuts-light.webp">
<img alt="The command search above a network, opened with the button that shows its shortcut" src="shortcuts.webp">
</picture>

## Snapshots

A snapshot saves a whole network under a name, so that every test can start from the same wallets, channels
and balances:

```bash
boltyard snapshot demo funded
boltyard restore demo funded            # replaces the current state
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

## Export, import and duplicate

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

### From Polar

Stop the network in Polar, export it there, and import the `.polar.zip` file.

| Comes across | Stays behind |
| --- | --- |
| Bitcoin Core, LND, Core Lightning and Eclair nodes, with their wallets, keys and names | Lightning Terminal, Taproot Assets and btcd nodes |
| The blockchain, channels, balances and payment history | Other Bitcoin Core nodes than the first |
| Where the nodes are on the canvas, and automatic mining | Custom images, start commands and payment simulations |

- Nodes run the same version from the official images. Versions before Bitcoin Core 27.0, LND 0.18.0 and Core
  Lightning 24.11.1 move up to those, and Core Lightning 25.12 to 25.12.1, because it cannot spend its coins.
- Eclair nodes run 0.14.10. Bitcoin Core moves up to 32.1 for them, and LND before 0.21 to 0.22.0. In Polar they
  share one on-chain wallet with Bitcoin Core. Here each gets a new one, and the coins from before stay with
  Bitcoin Core.
- Channels to a node that stays behind are still listed, but do not work.
- Certificates are new, so copy them again into apps that use them. Macaroons and runes stay the same.
- Do not run the network in Polar and in Boltyard at the same time.
