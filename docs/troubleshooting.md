[Boltyard](../README.md) / [Guides](../README.md#guides)

# Troubleshooting

Start with `boltyard status demo`, replacing `demo` with your network name.

## Quick checks

| Symptom | What to check |
| --- | --- |
| Nodes fail to start | Run `docker ps`. If it fails, start Docker and check [Docker access](install.md). Otherwise open the affected node’s logs. |
| A client cannot connect | Copy the current port from [Connect](connections.md). For Core Lightning, use `localhost` so the hostname matches the certificate. |
| A payment fails | Check `boltyard payments demo` for the failing hop. Verify outbound liquidity and give new channels a few seconds to propagate. |

If the problem persists, [report a bug](../CONTRIBUTING.md#report-a-bug).

## Known limits

- **Closing channels between LND and Core Lightning.** When LND closes a channel that Core Lightning
  opened, the two stall. Close it from the Core Lightning side, as the app always does.
- **Hold invoices.** Only LND and Lightning Terminal nodes can create them, because Core Lightning and Eclair
  need a plugin that their images do not include. Any node can pay them. Those created by other software can only
  be cancelled here.
- **Offers.** Core Lightning ignores a node that asks for invoices more than once in 250 ms, so paying offers in
  quick succession can fail. LND nodes name themselves in the offers that Boltyard creates. Those of `lncli` hide
  the node, and need a neighbor with other channels.
- **Payment routes.** LND reports payments it passed on up to 15 seconds later, so a route can appear in
  steps. Routes need every node on the way to be running, and LDK Server does not report its part yet.
- **Failed payments.** Core Lightning does not keep the reason, so Boltyard saves it for payments made with
  it. For those made by other software, only what the nodes on the way report is shown. LND and Lightning
  Terminal nodes that have been running since before updating to v0.0.3 need a restart to keep the
  whole route.
- **Eclair.** It has no Tor and no public address in Boltyard yet, and lists only failed payments that were made with
  Boltyard. After closing a channel by force it waits, like LND, for as many blocks as the other side asked for.
- **Payments that LND splits.** If some parts arrive and others fail, the receiver holds the ones that arrived
  for two minutes, so it takes that long until the payment fails.
- **Automatic payments.** They are part of a node's latest payments, so many of them push yours out of that list.
- **Statistics.** LND reports payments it passed on up to 15 seconds later, so **Routed** and **Earned** follow
  behind. LDK Server does not report its payments yet. If a node sends thousands of payments within seconds,
  some may be missing, and the panel says so. 900 payments in 8 seconds were all counted.
  Payments that would have to be split over several channels are skipped.
- **Older Lightning Terminal.** Versions with an LND that does not know Bitcoin Core 31 yet, such as
  `v0.13.0-alpha`, stop at once. Pick an older Bitcoin Core for them, just as for that LND by itself.
- **Downgrades.** Moving a node to an older version can fail, because nodes upgrade their database.
- **Payments right after opening a channel.** Nodes learn about each other's channels a few seconds
  later, so a routed payment sent at once can fail.
- **Large payments to LDK Server.** It accepts about 25% of an announced channel's capacity in flight.
  A larger payment from LND hangs for over a minute, then fails as "incorrect payment details".
