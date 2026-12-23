import { expect, test } from "vitest";
import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeState } from "./bindings/NodeState";
import { defaultPosition, links } from "./graph";

const channel = (id: string, peer: string, opened_by_us: boolean): Channel => ({
  id,
  funding_outpoint: `${id}:0`,
  peer_pubkey: peer,
  capacity_sat: 1000,
  local_msat: 1_000_000,
  remote_msat: 0,
  state: "active",
  opened_by_us,
});

const node = (name: string, channels: Channel[]): NodeState => ({
  name,
  kind: "lnd",
  tunnel: false,
  tor: false,
  version: "v0.22.0-beta",
  status: "running",
  error: null,
  ports: {},
  capabilities: null,
  info: { pubkey: `pk-${name}`, alias: name, version: "", onion: null, block_height: 1, synced: true },
  block_height: 1,
  balance: { onchain_sat: 0, onchain_spendable_sat: 0, lightning_sat: 0 },
  channels,
});

test("each channel is listed once, from its opener", () => {
  const network: NetworkState = {
    name: "n",
    nodes: [
      node("a", [channel("1", "pk-b", true), channel("2", "pk-b", false)]),
      node("b", [channel("1", "pk-a", false), channel("2", "pk-a", true)]),
    ],
  };
  expect(links(network).map((l) => [l.from, l.to, l.index])).toEqual([
    ["a", "b", 0],
    ["b", "a", 1],
  ]);
});

test("channels to nodes outside the network are skipped", () => {
  expect(links({ name: "n", nodes: [node("a", [channel("1", "pk-x", true)])] })).toEqual([]);
});

test("default positions never overlap", () => {
  const nodes = ["a", "b", "c", "d", "e"].map((n) => node(n, []));
  nodes.push({ ...node("btc", []), kind: "bitcoind" });
  const spots = nodes.map((n) => JSON.stringify(defaultPosition({ name: "n", nodes }, n.name)));
  expect(new Set(spots).size).toBe(spots.length);
});
