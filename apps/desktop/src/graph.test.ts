import { expect, test } from "vitest";
import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeState } from "./bindings/NodeState";
import { curve, defaultPosition, flow, links, nearestEnds, stops } from "./graph";

const channel = (id: string, peer: string, opened_by_us: boolean): Channel => ({
  id,
  funding_outpoint: `${id}:0`,
  short_id: `${id}x1x0`,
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
  lnc: false,
  version: "v0.22.0-beta",
  status: "running",
  error: null,
  ports: {},
  capabilities: null,
  info: {
    pubkey: `pk-${name}`,
    alias: name,
    version: "",
    onion: null,
    block_height: 1,
    synced: true,
  },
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

test("a payment flows through its own channels only, in its own direction", () => {
  const all = links({
    name: "n",
    nodes: [
      node("a", [channel("1", "pk-b", true)]),
      node("b", []),
      node("c", [channel("2", "pk-b", true), channel("3", "pk-a", true)]),
    ],
  });
  const path = [
    { from: "a", to: "b", channel: "1x1x0", amount_msat: 101 },
    { from: "b", to: "c", channel: "2x1x0", amount_msat: 100 },
  ];
  const route = {
    payment_hash: "",
    from: "a",
    to: "c",
    created_at: 0,
    amount_msat: 100,
    fee_msat: 1,
    paths: [path],
    complete: true,
  };
  expect(stops(path)).toEqual(["a", "b", "c"]);
  expect(all.map((l) => flow(route, l))).toEqual([
    { forward: true, amount_msat: 101 },
    { forward: false, amount_msat: 100 },
    undefined,
  ]);
});

test("channels start on the sides that face each other", () => {
  expect(nearestEnds({ x: 0, y: 0 }, { x: 400, y: 0 })).toEqual({ from: "right", to: "left" });
  expect(nearestEnds({ x: 400, y: 0 }, { x: 0, y: 0 })).toEqual({ from: "left", to: "right" });
  expect(nearestEnds({ x: 0, y: 0 }, { x: 0, y: 200 })).toEqual({ from: "right", to: "right" });
});

test("a line leaves each card on its own side, wherever the other card is", () => {
  for (const x of [-500, -50, 0, 50, 500]) {
    for (const from of ["left", "right"] as const) {
      for (const to of ["left", "right"] as const) {
        const { path } = curve({ x: 0, y: 0 }, { x, y: 10 }, { from, to }, 0);
        const [startX, , endX] = path.split("C")[1]!.split(/[ ,]/).map(Number);
        expect([Math.sign(startX!), Math.sign(endX! - x)]).toEqual(
          [from, to].map((side) => (side === "right" ? 1 : -1)),
        );
      }
    }
  }
});

test("default positions never overlap", () => {
  const nodes = ["a", "b", "c", "d", "e"].map((n) => node(n, []));
  nodes.push({ ...node("btc", []), kind: "bitcoind" });
  const spots = nodes.map((n) => JSON.stringify(defaultPosition({ name: "n", nodes }, n.name)));
  expect(new Set(spots).size).toBe(spots.length);
});
