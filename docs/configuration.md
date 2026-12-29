[Boltyard](../README.md) / [Guides](../README.md#guides)

# Configure nodes

Use a TOML file to repeat the same setup across machines. Use a snapshot to preserve wallets and balances too.

## Network files

Networks are stored in `~/.boltyard/networks`, and default versions in `~/.boltyard/settings.toml`.
`~/.boltyard/snapshots` describes snapshots, whose data is in Docker volumes.
`~/.boltyard/seen` holds what nodes last reported, so that channels stay visible while nodes are stopped.
Set `BOLTYARD_HOME` to use another folder. Changes apply the next time a node starts.

```toml
name = "custom"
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
args = ["--debuglevel=debug"]

[[node]]
name = "bob"
kind = "cln"
```

Save this as `custom.toml`. Run `boltyard new --file custom.toml` and then `boltyard up custom`.
Fund Alice and open a channel to Bob before expecting automatic payments to succeed.

## Node options

| Key | Meaning |
| --- | --- |
| `kind` | `bitcoind`, `lnd`, `cln`, `eclair`, `litd` or `ldk-server` |
| `version` | Tag of the official image. `0.14.10` for Eclair |
| `image` | Full image name, to run a build of your own instead |
| `command` | The node's whole startup command, if it has its own |
| `args` | Arguments added to that command |
| `env` | Environment variables |
| `tor` | Whether the node uses Tor. Not for `bitcoind`, `eclair` and `ldk-server` |
| `cashu` | Whether a Cashu mint runs with the node. LND and Core Lightning only |
| `lndhub` | Whether an LNDhub runs with the node. LND only |
| `lnc` | Whether apps can use Lightning Node Connect. LND only, because it is always on in Lightning Terminal |

## Startup commands

The **Config** tab of a node shows the whole command it starts with. Change any option, delete its line to turn
it off, or add more.

<img alt="The Config tab of alice with its startup command, one option per line" src="startup-command.webp">

The same from a terminal:

```bash
boltyard command custom alice                    # print the command
boltyard command custom alice --from lnd.txt     # use the one in this file
boltyard command custom alice --reset
```

- `{{name}}` stands for the node, `{{backendName}}` for Bitcoin Core, and `{{rpcUser}}` and `{{rpcPass}}` for its
  login. Polar uses the same names, so LND commands can be copied from there.
- Quote values with spaces, such as `--alias="my node"`. Lines that start with `#` are left out.
- Boltyard refuses a command without the ports and logins it needs to use the node. When the node itself refuses
  one, Boltyard shows its message. Wallets and channels stay.
- A node with its own command does not get later changes to Boltyard's defaults, until you reset it.

## Eclair

ACINQ publishes its image only for Intel and AMD, so Boltyard puts their release on a Java runtime. It does that by
itself the first time an Eclair node starts, which downloads about 200 MB. The
[Dockerfile](../images/eclair/Dockerfile) checks the release against a fixed checksum.

- Eclair needs Bitcoin Core 32 or newer. New networks with an Eclair node use 32.1. In one that has an older version,
  the app asks to update it when you add an Eclair node.
- LND before 0.21 and Lightning Terminal before 0.17 do not start with Bitcoin Core 32, so the app updates those
  nodes along with it. On the command line, update them first:

  ```bash
  boltyard set-version demo alice v0.22.0-beta   # only if it is older than 0.21
  boltyard set-version demo bitcoind 32.1
  boltyard add-node demo eclair
  ```
- Eclair keeps its on-chain coins in Bitcoin Core. Boltyard gives every node a wallet of its own there, whose name
  begins with `eclair`. Removing a node leaves its wallet in Bitcoin Core.
- To run another version, set `image` of the node to one that has Eclair in `/app/eclair-node` or `/opt/eclair`.
- Java may use up to 256 MB for objects. Set the environment variable `JAVA_OPTS` to change that.

## LDK Server

LDK Server has no published image. Build one before using `--ldk`:

```bash
docker build -t boltyard/ldk-server:e355309 images/ldk-server
```
