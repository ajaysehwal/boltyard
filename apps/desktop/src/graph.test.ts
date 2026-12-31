import { expect, test } from "vitest";
import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeState } from "./bindings/NodeState";
import type { Route } from "./bindings/Route";
import type { Template } from "./bindings/Template";
import {
  arrange,
  attempt,
  CARD,
  curve,
  defaultPosition,
  detours,
  draw,
  moves,
  flow,
  freePosition,
  links,
  nearestEnds,
  stops,
  templatePositions,
  withClosing,
  withOpening,
  type Link,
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
  cashu: false,
  cashu_running: false,
  lndhub: false,
  lndhub_running: false,
  web: null,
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

const balances = (local_msat: number, remote_msat: number) => ({ local_msat, remote_msat });

test("each channel is listed once, from its opener", () => {
  const network: NetworkState = {
    name: "n",
    mine_every: null,
    next_block_at: null,
    payments: null,
    payment_tally: null,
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
      payments: null,
      payment_tally: null,
      nodes: [node("a", [channel("1", "pk-x", true)])],
    }),
  ).toEqual([]);
});

test("payments are noticed by the balances they move, in the order they went", () => {
  const link = (id: string, from: string, to: string, local: number, remote: number): Link => ({
    id,
    from,
    to,
    index: 0,
    channel: { ...channel(id, `pk-${to}`, true), local_msat: local, remote_msat: remote },
  });
  const before = new Map(["ab", "cb", "cd", "ad"].map((id) => [id, balances(500, 500)]));
  // From a through b and c to d. The channel in the middle was opened by the receiving side.
  const paid = [
    link("ab", "a", "b", 398, 602),
    link("cb", "c", "b", 601, 399),
    link("cd", "c", "d", 400, 600),
    link("ad", "a", "d", 500, 500),
  ];
  expect([...moves(paid, before)]).toEqual([
    ["ab", { forward: true, step: 0 }],
    ["cb", { forward: false, step: 1 }],
    ["cd", { forward: true, step: 2 }],
  ]);
  // Around in a circle there is no first one.
  const circle = [link("ab", "a", "b", 400, 600), link("cb", "b", "a", 400, 600)];
  expect([...moves(circle, before).values()].map((m) => m.step)).toEqual([0, 0]);

  const none = (l: Link) => expect(moves([l], before).size).toBe(0);
  none(link("ab", "a", "b", 400, 500)); // On hold.
  none(link("ab", "a", "b", 510, 500)); // Another fee for closing it.
  none(link("new", "a", "b", 400, 600));
  const closing = link("ab", "a", "b", 0, 1000);
  none({ ...closing, channel: { ...closing.channel, state: "closing" } });
});

test("a payment flows through its own channels only, in its own direction", () => {
  const all = links({
    name: "n",
    mine_every: null,
    next_block_at: null,
    payments: null,
    payment_tally: null,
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
    failure: null,
  };
  expect(stops(path)).toEqual(["a", "b", "c"]);
  expect(all.map((l) => flow(route, l))).toEqual([
    { forward: true, amount_msat: 101, outcome: "paid" },
    { forward: false, amount_msat: 100, outcome: "paid" },
    undefined,
  ]);

  const at = { from: "b", to: "c", channel: "2x1x0" };
  const failed = { ...route, paths: [path.slice(0, 1)], failure: { reason: "", at } };
  expect(all.map((l) => flow(failed, l)?.outcome)).toEqual(["tried", "failed", undefined]);
});

test("a failed payment is told as far as it is known", () => {
  const hop = { from: "a", to: "b", channel: "1x1x0", amount_msat: 1 };
  const at = { from: "c", to: "d", channel: "3x1x0" };
  const steps = (route: Partial<Route>) =>
    attempt({
      payment_hash: "",
      from: "a",
      to: "d",
      created_at: 0,
      amount_msat: 1,
      fee_msat: 0,
      paths: [[hop]],
      complete: false,
      failure: { reason: "", at: null },
      ...route,
    }).map((s) => `${s.by} ${s.name}`);
  const reason = "";
  expect(steps({ failure: { reason, at: { ...at, from: "b" } }, complete: true })).toEqual([
    "start a",
    "hop b",
    "failure d",
  ]);
  expect(steps({ failure: { reason, at } })).toEqual([
    "start a",
    "hop b",
    "unknown c",
    "failure d",
  ]);
  expect(steps({})).toEqual(["start a", "hop b", "unknown d"]);
  expect(steps({ paths: [] })).toEqual(["start a", "failure d"]);
  expect(steps({ to: "b", complete: true })).toEqual(["start a", "hop b"]);
});

test("channels start on the sides that face each other", () => {
  expect(nearestEnds({ x: 0, y: 0 }, { x: 400, y: 0 })).toEqual({ from: "right", to: "left" });
  expect(nearestEnds({ x: 400, y: 0 }, { x: 0, y: 0 })).toEqual({ from: "left", to: "right" });
  expect(nearestEnds({ x: 0, y: 0 }, { x: 0, y: 200 })).toEqual({ from: "right", to: "right" });
  expect(nearestEnds({ x: 0, y: 0 }, { x: 200, y: 200 })).toEqual({ from: "right", to: "right" });
});

test("a line on the sides that suit two cards never has to go around one", () => {
  const from = { x: 0, y: 0 };
  for (let x = -600; x <= 600; x += 8) {
    const to = { x, y: 200 };
    expect(detours(from, to, nearestEnds(from, to))).toBe(false);
  }
  expect(detours(from, { x: 144, y: 200 }, { from: "left", to: "right" })).toBe(true);
  expect(detours(from, { x: 400, y: 0 }, { from: "right", to: "right" })).toBe(true);
  // Either side is fine where one is above the other, so the line stays where it is.
  expect(detours(from, { x: 144, y: 200 }, { from: "left", to: "left" })).toBe(false);
});

test("a line passes neither of its cards, however close they are", () => {
  const room = { above: 53, below: 53 };
  for (let dx = -240; dx <= 240; dx += 24)
    for (const dy of [-400, -160, -140, 140, 160, 400])
      for (const from of ["left", "right"] as const)
        for (const to of ["left", "right"] as const) {
          const x = (side: string) => (side === "right" ? CARD.width : 0);
          const start = { x: x(from), y: 53 };
          const end = { x: dx + x(to), y: dy + 53 };
          const { at } = curve(start, end, { from, to }, { from: room, to: room });
          for (let i = 0; i <= 60; i++) {
            const p = at(i / 60);
            for (const [left, top] of [
              [0, 0],
              [dx, dy],
            ] as const) {
              const inside =
                p.x > left + 1 && p.x < left + CARD.width - 1 && p.y > top + 1 && p.y < top + 105;
              expect(inside, `${from}/${to} ${dx},${dy}`).toBe(false);
            }
          }
        }
});

test("a line leaves each card on its own side, wherever the other card is", () => {
  for (const x of [-500, -50, 0, 50, 500]) {
    for (const from of ["left", "right"] as const) {
      for (const to of ["left", "right"] as const) {
        const { path } = curve({ x: 0, y: 0 }, { x, y: 10 }, { from, to });
        const [startX, , endX] = path.split("C")[1]!.split(/[ ,]/).map(Number);
        expect([Math.sign(startX!), Math.sign(endX! - x)]).toEqual(
          [from, to].map((side) => (side === "right" ? 1 : -1)),
        );
      }
    }
  }
});

test("a channel being closed says so, and does not hide a new one between the same nodes", () => {
  const known = links(network([["a", "b"]]));
  const closing = withClosing(known, [known[0]!.channel.funding_outpoint!]);
  expect(closing.map((l) => l.channel.state)).toEqual(["closing"]);
  expect(known[0]!.channel.state).toBe("active");
  const all = withOpening(closing, [{ from: "a", to: "b", capacity: 5, others: [] }]);
  expect(all.map((l) => l.channel.state)).toEqual(["closing", "pending"]);
  expect(withClosing(known, ["other:0"])[0]).toBe(known[0]);
});

test("a line to the far side of a card goes around it", () => {
  const rooms = { from: { above: 53, below: 53 }, to: { above: 100, below: 40 } };
  for (const side of ["left", "right"] as const) {
    const out = side === "right" ? 1 : -1;
    for (const y of [-300, 0, 300]) {
      const near = { x: 0, y };
      const far = { x: 352 * out, y: 0 };
      const there = curve(near, far, { from: side, to: side }, rooms);
      const swapped = { from: rooms.to, to: rooms.from };
      const back = curve(far, near, { from: side, to: side }, swapped);
      for (let i = 0; i <= 60; i++) {
        const at = there.at(i / 60);
        const inside = at.x * out > 129 && at.x * out < 351 && at.y > -99 && at.y < 39;
        expect(inside).toBe(false);
        const same = back.at(1 - i / 60);
        expect(same.x).toBeCloseTo(at.x);
        expect(same.y).toBeCloseTo(at.y);
      }
      expect(there.at(0)).toEqual(near);
      expect(there.at(1)).toEqual(far);
    }
  }
});

test("a line between two sides that point away from each other passes no card", () => {
  const rooms = { from: { above: 53, below: 53 }, to: { above: 90, below: 40 } };
  const ends = { from: "right", to: "left" } as const;
  // The other card is to the left, a bit lower or higher, or right above or below.
  for (const [dx, dy] of [
    [-400, 0],
    [-400, 60],
    [-400, -300],
    [0, 200],
    [0, -200],
  ] as const) {
    const from = { x: CARD.width, y: 0 };
    const to = { x: dx, y: dy };
    const { at } = curve(from, to, ends, rooms);
    expect([at(0), at(1)]).toEqual([from, to]);
    for (let i = 0; i <= 60; i++) {
      const { x, y } = at(i / 60);
      const covered = (left: number, top: number, bottom: number) =>
        x > left + 1 && x < left + CARD.width - 1 && y > top + 1 && y < bottom - 1;
      expect(covered(0, -53, 53) || covered(dx, dy - 90, dy + 40)).toBe(false);
    }
  }
});

test("default positions never overlap", () => {
  const nodes = ["a", "b", "c", "d", "e"].map((n) => node(n, []));
  nodes.push({ ...node("btc", []), kind: "bitcoind" });
  const spots = nodes.map((n) =>
    JSON.stringify(
      defaultPosition(
        {
          name: "n",
          mine_every: null,
          next_block_at: null,
          payments: null,
          payment_tally: null,
          nodes,
        },
        n.name,
      ),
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
  expect(freePosition({ x: 0, y: 40 }, taken)).toEqual({ x: 0, y: 420 });
});

const network = (pairs: [string, string][], alone: string[] = []): NetworkState => {
  const names = [...new Set([...pairs.flat(), ...alone])];
  const nodes = names.map((name) =>
    node(
      name,
      pairs.flatMap(([a, b], i) => (a === name ? [channel(`${i}`, `pk-${b}`, true)] : [])),
    ),
  );
  return {
    name: "n",
    mine_every: null,
    next_block_at: null,
    payments: null,
    payment_tally: null,
    nodes: [...nodes, { ...node("btc", []), kind: "bitcoind" }],
  };
};

test("arranged nodes never overlap, and channels never skip a column", () => {
  const ring: [string, string][] = [
    ["a", "b"],
    ["b", "c"],
    ["c", "d"],
    ["d", "a"],
    ["x", "y"],
  ];
  const chain = Array.from({ length: 9 }, (_, i): [string, string] => [`n${i}`, `n${i + 1}`]);
  for (const pairs of [ring, chain, []]) {
    const all = network(pairs, ["alone", "too"]);
    const spots = arrange(all);
    expect(Object.keys(spots).sort()).toEqual(all.nodes.map((n) => n.name).sort());
    const cards = Object.values(spots);
    for (const [i, a] of cards.entries())
      for (const b of cards.slice(i + 1))
        expect(Math.abs(a.x - b.x) >= CARD.width || Math.abs(a.y - b.y) >= CARD.height).toBe(true);
    for (const [a, b] of pairs)
      expect(Math.abs(spots[a]!.x - spots[b]!.x)).toBeLessThanOrEqual(400);
  }
});

test("arranged channels lead to the right, from the node that opened them", () => {
  const spots = arrange(
    network([
      ["customer-1", "hub"],
      ["customer-2", "hub"],
      ["hub", "shop"],
    ]),
  );
  expect(spots["customer-1"]!.x).toBe(spots["customer-2"]!.x);
  expect(spots["customer-1"]!.x).toBeLessThan(spots.hub!.x);
  expect(spots.hub!.x).toBeLessThan(spots.shop!.x);
});

test("every channel has a port of its own, in the order of where it leads", () => {
  const all = links(
    network([
      ["a", "low"],
      ["a", "high"],
      ["a", "high"],
    ]),
  );
  const spots = { a: { x: 0, y: 200 }, low: { x: 400, y: 400 }, high: { x: 400, y: 0 } };
  const { cards, labels } = draw(all, spots, (l) => nearestEnds(spots.a, spots[l.to as "low"]));
  const [low, high, second] = all.map((l) => l.id);
  expect(cards.a!.ports.map((p) => p.id)).toEqual([high, second, low]);
  // The same order on the other card, so the two never cross.
  expect(cards.high!.ports.map((p) => p.id)).toEqual([high, second]);
  expect(cards.a!.ports.every((p) => p.opener && p.side === "right")).toBe(true);
  expect(cards.high!.ports.every((p) => !p.opener && p.side === "left")).toBe(true);
  expect(labels.get(high!)).not.toBe(labels.get(second!));
});

test("a line that goes over a card starts above the ones that lead straight to it", () => {
  const all = links(
    network([
      ["a", "b"],
      ["a", "b"],
    ]),
  );
  const [straight, over] = all.map((l) => l.id);
  const spots = { a: { x: 0, y: 0 }, b: { x: 400, y: 40 } };
  const { cards } = draw(all, spots, ({ id }) => ({
    from: "right",
    to: id === over ? "right" : "left",
  }));
  expect(cards.a!.ports.map((p) => p.id)).toEqual([over, straight]);
});

test("a card grows with its channels, and always has room for one more", () => {
  for (const count of [0, 1, 3, 4, 6, 20]) {
    const all = links(network(Array.from({ length: count }, () => ["a", "b"])));
    const spots = { a: { x: 0, y: 0 }, b: { x: 400, y: 0 } };
    const { a } = draw(all, spots, () => ({ from: "right", to: "left" })).cards;
    const places = [...a!.ports.map((p) => p.y), a!.free.right];
    expect(places).toHaveLength(count + 1);
    expect(places).toEqual([...new Set(places)].sort((x, y) => x - y));
    expect(places[0]).toBeGreaterThan(5);
    expect(places.at(-1)).toBeLessThan(a!.height - 5);
    expect(a!.height).toBeGreaterThanOrEqual(CARD.height);
    // Rows are 184 apart, so a card never reaches the next one.
    expect(a!.height).toBeLessThanOrEqual(172);
  }
});

test("a channel being opened is drawn until its node reports it", () => {
  const known = links(network([["a", "b"]]));
  const [other] = known.map((l) => l.channel.funding_outpoint!);
  const ends = { from: "left", to: "right" } as const;
  const opening = { from: "a", to: "b", capacity: 1000, ends };
  const before = withOpening(known, [{ ...opening, others: [other!] }]);
  expect(before.map((l) => [l.index, !!l.opening, l.ends])).toEqual([
    [0, false, undefined],
    [1, true, ends],
  ]);
  // Reported, whatever its state is, it takes over the sides that were chosen.
  const after = withOpening(known, [{ ...opening, others: [] }]);
  expect(after.map((l) => [!!l.opening, l.ends])).toEqual([[false, ends]]);
  const done = { ...opening, others: [other!], outpoint: other! };
  expect(withOpening(known, [done]).map((l) => [!!l.opening, l.ends])).toEqual([[false, ends]]);
  expect(withOpening([], [done])).toEqual([]);
});

test("each of several channels being opened is drawn until it is reported itself", () => {
  const known = links(network([["a", "b"]]));
  const opening = { from: "a", to: "b", capacity: 1000, others: [] };
  expect(withOpening(known, [opening, opening]).map((l) => !!l.opening)).toEqual([false, true]);
  expect(withOpening(known, [{ ...opening, capacity: 5 }]).map((l) => !!l.opening)).toEqual([
    false,
    true,
  ]);
});
