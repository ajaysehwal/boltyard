[Boltyard](../README.md) / [Guides](../README.md#guides)

# Test Lightning payments

Use a fresh network for each scenario. Stop it with `boltyard down NAME` when you finish.

## Follow a route

Alice pays Carol through Bob. It runs along the channels once, whichever
software made it. Select it in Alice’s **Payments** tab to see the route and what each channel carried.
Forwarded payments can take up to 15 seconds to appear on LND.

```bash
boltyard new route --template routed-payment
invoice=$(boltyard invoice route carol 5000)
boltyard pay route alice "$invoice"
boltyard payments route
```

## Reproduce a failure

Repeat the payment with a different channel balance. Bob has no outbound liquidity toward Carol,
so the last command should fail.

```bash
boltyard new dry --template no-liquidity
invoice=$(boltyard invoice dry carol 5000)
boltyard pay dry alice "$invoice"
```

Run `boltyard payments dry` to inspect the failure. The canvas marks the failed route in red.

## Hold invoices

On the [first payment network](../README.md#first-payment), use an LND or Lightning Terminal
recipient to delay settlement.

```bash
invoice=$(boltyard invoice demo bob 5000 --hold)
boltyard pay demo alice "$invoice"
```

In a second terminal, run `boltyard hold-ls demo bob`.
Replace `HASH` with the payment hash from the list. Run `boltyard settle demo bob HASH` to
complete the payment or `boltyard cancel demo bob HASH` to release the funds.

## BOLT 12 offers

An offer is like an invoice that can be paid many times. Choose **Offer** in **Create invoice**, and paste offers
into **Pay invoice**.

| | Create offers | Pay offers |
| --- | --- | --- |
| Core Lightning | Yes | Yes |
| Eclair | Yes | Yes |
| LND, Lightning Terminal | With options, from LND 0.22 | No |

LND needs these lines in the startup command of a **new** node, before its first start. It does not move the data of
an existing node to SQLite, and such a node no longer starts with them:

```
--db.backend=sqlite
--db.use-native-sql
--protocol.bolt12-offers
```

A node that is added to a running network starts at once, so stop the network first. In Lightning Terminal, the
options start with `--lnd.` instead of `--`.

On `main`, use the two Core Lightning nodes in the mixed template to pay an offer with no fixed amount.

```bash
boltyard new offers --template mixed
offer=$(boltyard offer offers carol)
boltyard pay offers dave "$offer" --amount 2000
```

## Automatic mining

The following examples use the `demo` network from the [quickstart](../README.md#first-payment).

In the app, open the menu next to **Mine block** and pick an interval. The toolbar counts down to the next block
while it is on. It is saved with the network and pauses while the network is stopped or the app is closed.

The command line mines for as long as the command runs, for example in the background of a test:

```bash
boltyard mine demo --every 30s          # or 5m, or 1h, until Ctrl+C
```

Payments on hold end when enough blocks have passed, and short intervals get there sooner.

## Automatic payments

In the app, open **Payments** in the toolbar and choose who pays, who is paid, the amounts and the time between
payments. Each payment is a real invoice between two random nodes of your choice. Each one runs along its
channels once, and settings can be changed at any time.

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

## Live statistics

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

<img alt="Paid and failed payments over the last 3 minutes, and the numbers of every node, below the network" src="statistics.webp">
