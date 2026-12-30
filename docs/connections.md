[Boltyard](../README.md) / [Guides](../README.md#guides)

# Connect a wallet or app

Select a node and open **Connect** for its addresses and credentials. **Services** has everything that can be turned
on for it: a Cashu mint, LNDhub, Tor, Lightning Node Connect and a tunnel. Use the least privileged credential your app needs. Keep credentials, pairing phrases and QR codes out of logs and screenshots.

## Nodes and ports

| Implementation | Desktop app | Command line | Ports |
| --- | --- | --- | --- |
| Bitcoin Core | Yes | Yes | RPC `18443`, P2P `18444`, ZMQ `28334` `28335` |
| LND | Yes | Yes | P2P `9735`, REST `8080`, gRPC `10009` |
| Core Lightning | Yes | Yes | P2P `9735`, REST `3010`, gRPC `9736` |
| Eclair | Yes | Yes | P2P `9735`, API `8080` |
| Lightning Terminal | Yes | Yes | The ports of LND, web `8443` (HTTPS) and `8444` (HTTP) |
| LDK Server | On hold | Yes | |
| LNDhub | Planned | Planned | |

Each port is published on `127.0.0.1` under the same number, or the next free one: the first LND node
gets `8080` for REST and the second `8081`. A node keeps its ports, also while it is stopped. If another
program uses one by the time the node starts, only that port moves, and Boltyard tells you.

## Credentials

- **Addresses** of every API, and the one for other Lightning nodes.
- **Macaroons and runes** by permission: admin, read-only, invoices and more, also for Lightning Terminal and
  Taproot Assets. Boltyard creates the limited runes of Core Lightning when you first open the tab.
- **Certificates**, as PEM, base64 or hex.
- **Files.** Pick **File** to save them all in `~/.boltyard/credentials`, for tools that want a path. Removing the node deletes these files.
- **Copy .env** and **Copy curl**, to paste into a project or a terminal.

Run `boltyard connect demo alice` for connection details. On `main`, use
`boltyard connect demo alice --login read-only --env` for read-only environment variables.

For Core Lightning, gRPC takes the CA
certificate, the client certificate and the client key, which always allow everything, and REST takes the CA
certificate and a rune. Use `localhost` there, because its certificates are not valid for `127.0.0.1`.

<img alt="The Connect tab of a Core Lightning node, with its addresses and a rune that can do everything" src="connect-cln.webp" height="480">

## Lightning Terminal

A Lightning Terminal node is an LND node with Lightning Labs' web interface and Taproot Assets, all in one
container. Everything that works with LND works with it too.

```bash
boltyard new terminal --lnd 1 --litd 1      # or: boltyard add-node terminal litd
boltyard up terminal
boltyard web terminal bob                   # the address and the password of its web interface
```

In the app, the **Connect** tab shows both, with a button that opens the page in your browser. `litcli`,
`lncli` and `tapcli` work in the node's terminal. Loop and Pool are off, because they need servers that do
not exist on regtest.

## Remote access

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="phone-dark.png">
  <img alt="The Services tab of a node, with a QR code for a wallet and its onion addresses" src="phone-light.png">
</picture>

Turn on Tor or open a tunnel in a node's **Services** tab. It then shows a QR code for wallets that accept
LND Connect or CLNRest links, such as ZEUS. **Anyone with that link controls the node.**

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
Terminal node with a pairing phrase instead of an address, a certificate and a macaroon. The **Services** tab lists the sessions
of a node, also those that have ended, and creates and revokes them. So does the command line:

```sh
boltyard lnc-add demo alice --label "My app"
boltyard lnc-ls demo alice --all
boltyard lnc-revoke demo alice ID
```

Replace `ID` with the session ID from `lnc-ls`.

- Each phrase works for one app, which has to use it within 10 minutes. Without `--admin`, the app can
  only read.
- Apps and nodes meet at a mailbox server, which passes on encrypted messages. That is Lightning Labs'
  `mailbox.terminal.lightning.today:443`, so both sides need internet access. To use another, add
  `--mailbox host:port`. Browsers only accept one with a trusted certificate.
- For an LND node, Lightning Terminal runs next to it and uses about 30 MB of memory. Its image, about
  300 MB, is downloaded the first time. Turning this on or off restarts the node.
- Lightning Terminal nodes have this built in, so there is nothing to turn on.

## Cashu mints

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="cashu-dark.png">
  <img alt="The Services tab of a node, with the address of its Cashu mint" src="cashu-light.png">
</picture>

An LND or Core Lightning node can run a [CDK mint](https://github.com/cashubtc/cdk). Select the node, then
**Services → Enable Cashu mint**, and copy the address into a test wallet on this computer. Request a top-up and
pay its invoice from another node. For the other direction, create an invoice on that node and pay it with ecash.

```sh
boltyard new ecash --template mixed
boltyard cashu ecash alice on     # start the mint and print its address
boltyard cashu ecash alice        # show its address
boltyard cashu ecash alice off    # stop it and keep its data
```

- **Address.** The mint keeps it when the node restarts, is renamed or goes back to a snapshot.
- **Phones.** Choose **Use from a phone** and confirm, or use `publish` and `unpublish` instead of `on`. This
  temporary Cloudflare address leads only to the mint. Anyone who has it can use the mint, Cloudflare can read
  the traffic, and it ends when the node stops.
- **Data.** The keys and database of the mint are part of the node's data, so also of its snapshots and exports.
- **Snapshots.** Going back to one also takes back the mint, but not your wallet. Use a separate test wallet,
  and keep its state from the same time.
- **Problems.** A mint that cannot start does not keep the network from starting. Its logo on the canvas gets an
  amber dot, and the **Services** tab says why.

Turn off the mint before deleting its node.

## LNDhub accounts

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="lndhub.webp">
  <img alt="The LNDhub accounts of a node with their balances, in front of the Services tab" src="lndhub-light.webp">
</picture>

An LNDhub gives several wallets accounts on one LND node. Each has its own balance, and they share the channels
of the node. Wallets such as ZEUS and BlueWallet can use it. Select the node, then **Services → Enable LNDhub →
New account**, and import the link of the account in a wallet. **Accounts** lists all of them. Select one to see
its balance and link, or to add funds.

```sh
boltyard new shop --template mixed
boltyard lndhub shop alice on                            # start the hub and print its address
boltyard lndhub-add shop alice --label Ann --sats 10000  # create an account and print its link
boltyard lndhub shop alice                               # show the address and all accounts
boltyard lndhub-fund shop alice <login> 5000             # add test sats
boltyard lndhub shop alice off                           # stop it and keep the accounts
```

- **Funds.** **Add funds** gives an account test sats without a payment. Accounts can also be paid with an
  invoice. The hub does not check that the channels of the node can cover all balances.
- **Payments.** Accounts of one hub pay each other at once and without a fee. Payments to other nodes use the
  channels of the node. The sats and the highest possible fee (1%, or 10 sats if that is more) are held back
  until the payment is done, and what was not needed comes back.
- **Emulators.** Wallets in the iOS Simulator use the normal link. In the Android emulator, replace
  `127.0.0.1` in the link with `10.0.2.2`.
- **Phones.** The links only work on this computer at first. Choose **Use from a phone** and confirm, or use
  `publish` and `unpublish` instead of `on`. The links then have a temporary Cloudflare address, which leads only
  to the hub and is another one each time, and each account shows a QR code. Anyone who has the address can
  create an account, and Cloudflare can read the traffic, including logins.
- **Data.** Accounts are part of the node's data, so also of its snapshots and exports. An export holds their
  logins. They stay when the node restarts or is renamed, and are deleted with it.
- **Access.** The hub can create, look up and pay invoices of the node. It cannot open channels or move its coins.
- **Limits.** There are no on-chain deposits and no onion address. Only LND nodes can have a hub.
- **Problems.** A hub that cannot start does not keep the network from starting. Its mark on the canvas gets an
  amber dot, and the **Services** tab says why.

The hub is a small server that is part of Boltyard, because
[LndHub.go](https://github.com/getAlby/lndhub.go) cannot pay with LND 0.21 or newer.
