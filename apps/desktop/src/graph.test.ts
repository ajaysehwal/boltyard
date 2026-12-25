import { expect, test } from "vitest";
import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeState } from "./bindings/NodeState";
import type { Template } from "./bindings/Template";
import {
  curve,
  defaultPosition,
  flow,
  freePosition,
  links,
  nearestEnds,
  stops,
  templatePositions,
} from "./graph";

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
    mine_every: null,
    next_block_at: null,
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
  expect(
    links({
      name: "n",
      mine_every: null,
      next_block_at: null,
      nodes: [node("a", [channel("1", "pk-x", true)])],
    }),
  ).toEqual([]);
});

test("a payment flows through its own channels only, in its own direction", () => {
  const all = links({
    name: "n",
    mine_every: null,
    next_block_at: null,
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
  const spots = nodes.map((n) =>
    JSON.stringify(
      defaultPosition({ name: "n", mine_every: null, next_block_at: null, nodes }, n.name),
    ),
  );
  expect(new Set(spots).size).toBe(spots.length);
});

test("nodes of a template keep their place when others are renamed, removed or added", () => {
  const template: Template = {
    id: "t",
    title: "",
    description: "",
    node: [
      { name: "alice", kind: "lnd", at: [0, 0] },
      { name: "bob", kind: "lnd", at: [1, 0] },
      { name: "carol", kind: "lnd", at: [1, 2] },
    ],
    channel: [],
  };
  const names = new Map([
    ["alice", "bob"],
    ["carol", "carol"],
  ]);
  const positions = templatePositions(template, names, ["dave"]);
  expect(positions.bob).toEqual({ x: 0, y: 0 });
  expect(positions.carol).toEqual({ x: 400, y: 190 });
  expect(positions.dave).toEqual({ x: 0, y: 380 });
  expect(positions.bitcoind!.y).toBeGreaterThan(positions.dave!.y + 150);
  expect(Object.keys(positions)).toHaveLength(4);
});

test("a node without a place never covers another one", () => {
  const taken = [
    { x: 0, y: 0 },
    { x: 0, y: 190 },
  ];
  expect(freePosition({ x: 400, y: 0 }, taken)).toEqual({ x: 400, y: 0 });
  expect(freePosition({ x: 0, y: 40 }, taken)).toEqual({ x: 0, y: 325 });
});
