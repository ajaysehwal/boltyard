import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { Route } from "./bindings/Route";
import type { RouteHop } from "./bindings/RouteHop";
import type { Template } from "./bindings/Template";

export interface Link {
  id: string;
  /** The node that opened the channel. */
  from: string;
  to: string;
  channel: Channel;
  /** Position among channels between the same two nodes, used to draw them apart. */
  index: number;
  /** Not known to any node yet. */
  opening?: boolean;
}

export interface Position {
  x: number;
  y: number;
}

/** Channels between nodes of this network, each listed once, from the side that opened it. */
export function links({ nodes }: NetworkState): Link[] {
  const byPubkey = new Map(
    nodes.flatMap((n) => (n.info ? [[n.info.pubkey, n.name] as const] : [])),
  );
  const seen = new Map<string, number>();
  const result: Link[] = [];
  for (const node of nodes) {
    for (const channel of node.channels) {
      const to = byPubkey.get(channel.peer_pubkey);
      if (!channel.opened_by_us || !to) continue;
      const pair = [node.name, to].sort().join("/");
      const index = seen.get(pair) ?? 0;
      seen.set(pair, index + 1);
      result.push({
        id: channel.funding_outpoint ?? channel.id,
        from: node.name,
        to,
        channel,
        index,
      });
    }
  }
  return result;
}

export interface Opening {
  from: string;
  to: string;
  capacity: number;
}

/** Adds channels that are being opened, until the node that opens them reports them. */
export function withOpening(known: Link[], opening: Opening[]): Link[] {
  const same = (l: Link, from: string, to: string) => l.from === from && l.to === to;
  const fresh = opening.filter(
    ({ from, to }) => !known.some((l) => same(l, from, to) && l.channel.state === "pending"),
  );
  return fresh.reduce(
    (all, { from, to, capacity }, i) => [
      ...all,
      {
        id: `opening/${from}/${to}/${i}`,
        from,
        to,
        index: all.filter((l) => same(l, from, to) || same(l, to, from)).length,
        opening: true,
        channel: {
          id: "",
          funding_outpoint: null,
          short_id: null,
          peer_pubkey: "",
          capacity_sat: capacity,
          local_msat: capacity * 1000,
          remote_msat: 0,
          state: "pending",
          opened_by_us: true,
        },
      },
    ],
    known,
  );
}

/** The nodes on a path, from the sender on. */
export const stops = (path: RouteHop[]) => [
  ...path.slice(0, 1).map((h) => h.from),
  ...path.map((h) => h.to),
];

export interface Flow {
  /** Whether the payment went from the node that opened the channel to the other one. */
  forward: boolean;
  amount_msat: number;
}

/** What a payment moved through one channel, or nothing if it went elsewhere. */
export function flow(route: Route, { from, channel }: Link): Flow | undefined {
  const hops = route.paths.flat().filter((h) => h.channel === channel.short_id);
  if (!hops[0]) return undefined;
  return {
    forward: hops[0].from === from,
    amount_msat: hops.reduce((sum, h) => sum + h.amount_msat, 0),
  };
}

export type Side = "left" | "right";

/** The sides of the two cards that a channel is attached to. */
export interface Ends {
  from: Side;
  to: Side;
}

/** The ends that suit two cards best where they are now. */
export function nearestEnds(from: Position, to: Position): Ends {
  const distance = to.x - from.x;
  // One above the other, the line looks best going round on one side.
  if (Math.abs(distance) < 120)
    return distance >= 0 ? { from: "right", to: "right" } : { from: "left", to: "left" };
  return distance > 0 ? { from: "right", to: "left" } : { from: "left", to: "right" };
}

const outward = (side: Side) => (side === "right" ? 1 : -1);

/** The line of a channel. It leaves each card straight, wherever the other card is. */
export function curve(from: Position, to: Position, ends: Ends) {
  const height = Math.abs(to.y - from.y);
  const loops = ends.from === ends.to;
  const reach = (side: Side, distance: number) => {
    const ahead = distance * outward(side);
    // A line that goes round on one side bulges with its height, so that it clears what is between.
    const least = loops ? 48 + height * 0.2 : 60;
    return outward(side) * Math.max(least, ahead > 0 ? ahead / 2 : 6 * Math.sqrt(-ahead));
  };
  const start = reach(ends.from, to.x - from.x);
  const end = reach(ends.to, from.x - to.x);
  // Two ends that point away from each other would hide the line behind the cards, so go below them.
  const away = start * (to.x - from.x) < 0 && end * (from.x - to.x) < 0;
  const below = away ? Math.max(0, 180 - height) : 0;
  const points = [
    from,
    { x: from.x + start, y: from.y + below },
    { x: to.x + end, y: to.y + below },
    to,
  ] as const;
  const [a, b, c, d] = points;
  return {
    path: `M${a.x},${a.y} C${b.x},${b.y} ${c.x},${c.y} ${d.x},${d.y}`,
    /** The point at a share of the way, from 0 to 1. */
    at: (t: number): Position => {
      const mix = (axis: "x" | "y") =>
        (1 - t) ** 3 * a[axis] +
        3 * (1 - t) ** 2 * t * b[axis] +
        3 * (1 - t) * t ** 2 * c[axis] +
        t ** 3 * d[axis];
      return { x: mix("x"), y: mix("y") };
    },
  };
}

/** The size of the card of a Lightning node. Lines are drawn to it before it is measured. */
export const CARD = { width: 224, height: 126 };
/** The most that two lines on one side of a card are apart. */
const GAP = 20;

/** Where on a line its label can be, the best first. */
const SPOTS = [0.5, 0.42, 0.58, 0.34, 0.66, 0.26, 0.74, 0.18, 0.82];

/** How a channel is drawn between its two cards. */
export interface Drawing {
  ends: Ends;
  /** How far from the middle of its side each end is attached. */
  offsets: { from: number; to: number };
  /** Where on the line its label is, from 0 to 1. */
  label: number;
}

/** Where a line is attached to a card. */
export const anchor = (card: Position, side: Side, offset: number): Position => ({
  x: card.x + (side === "right" ? CARD.width : 0),
  y: card.y + CARD.height / 2 + offset,
});

/**
 * Gives every channel its own place on the cards, in the order of where they lead, and a spot for
 * its label where it covers as little as possible.
 */
export function draw(
  links: Link[],
  spots: Record<string, Position>,
  endsOf: (link: Link) => Ends,
): Map<string, Drawing> {
  const drawings = new Map<string, Drawing>();
  const sides = new Map<string, { link: Link; end: "from" | "to"; order: number }[]>();
  for (const link of links) {
    const ends = endsOf(link);
    drawings.set(link.id, { ends, offsets: { from: 0, to: 0 }, label: 0.5 });
    for (const end of ["from", "to"] as const) {
      const here = spots[link[end]]!;
      const there = spots[link[end === "from" ? "to" : "from"]]!;
      const loops = ends.from === ends.to;
      const below = there.y > here.y;
      // Lines that go round stay outside of all others. Several between two cards must not cross.
      const order =
        there.y + (loops ? (below ? 1e6 : -1e6) : 0) + link.index * (loops && below ? -0.01 : 0.01);
      const key = `${link[end]}/${ends[end]}`;
      sides.set(key, [...(sides.get(key) ?? []), { link, end, order }]);
    }
  }
  for (const side of sides.values()) {
    const gap = Math.min(GAP, (CARD.height - 28) / Math.max(1, side.length - 1));
    side
      .sort((a, b) => a.order - b.order)
      .forEach(({ link, end }, i) => {
        drawings.get(link.id)!.offsets[end] = (i - (side.length - 1) / 2) * gap;
      });
  }
  const labels: Position[] = [];
  const near = (a: Position, b: Position, x: number, y: number) =>
    Math.abs(a.x - b.x) < x && Math.abs(a.y - b.y) < y;
  const cards = Object.values(spots).map(({ x, y }) => ({
    x: x + CARD.width / 2,
    y: y + CARD.height / 2,
  }));
  const curves = links.map(({ id, from, to }) => {
    const { ends, offsets } = drawings.get(id)!;
    return curve(
      anchor(spots[from]!, ends.from, offsets.from),
      anchor(spots[to]!, ends.to, offsets.to),
      ends,
    );
  });
  const traces = curves.map((line) => Array.from({ length: 21 }, (_, i) => line.at(i / 20)));
  links.forEach(({ id }, i) => {
    /** How bad a spot is: covering things is worse than being far from the middle. */
    const cost = (t: number) => {
      const at = curves[i]!.at(t);
      const covered =
        labels.filter((l) => near(l, at, 84, 28)).length +
        cards.filter((c) => near(c, at, CARD.width / 2 + 34, CARD.height / 2 + 14)).length;
      const crossed = traces.filter((t, j) => j !== i && t.some((p) => near(p, at, 42, 16))).length;
      return covered * 10 + crossed + Math.abs(t - 0.5);
    };
    const label = SPOTS.reduce((a, b) => (cost(b) < cost(a) ? b : a));
    drawings.get(id)!.label = label;
    labels.push(curves[i]!.at(label));
  });
  return drawings;
}

const COLUMN = 352;
const ROW = 184;

/**
 * Positions that follow the channels: every node is one column from the nodes it has channels with,
 * or in the same one, so no line has to pass behind a card.
 */
export function arrange(network: NetworkState): Record<string, Position> {
  const channels = links(network);
  const lightning = network.nodes.filter((n) => n.kind !== "bitcoind").map((n) => n.name);
  const peers = new Map(
    lightning.map((name) => [
      name,
      channels.flatMap((l) => (l.from === name ? [l.to] : l.to === name ? [l.from] : [])),
    ]),
  );
  /** The nodes that can be reached, by the number of channels on the way. */
  const layers = (root: string) => {
    const seen = new Set([root]);
    const found = [[root]];
    for (;;) {
      const next = [...new Set(found.at(-1)!.flatMap((n) => peers.get(n)!))].filter(
        (n) => !seen.has(n),
      );
      if (!next.length) return found;
      next.forEach((n) => seen.add(n));
      found.push(next);
    }
  };
  const positions: Record<string, Position> = {};
  let top = 0;
  let width = 1;
  const placed = new Set<string>();
  const connected = lightning.filter((n) => peers.get(n)!.length);
  for (const name of connected) {
    if (placed.has(name)) continue;
    const members = layers(name).flat();
    /** How many more channels lead to the right than to the left. */
    const forward = (columns: string[][]) => {
      const column = new Map(columns.flatMap((names, i) => names.map((n) => [n, i] as const)));
      return channels
        .filter((l) => column.has(l.from))
        .reduce((sum, l) => sum + Math.sign(column.get(l.to)! - column.get(l.from)!), 0);
    };
    const options = members.map(layers).sort((a, b) => a.length - b.length);
    const fitting = options.filter((o) => o.length <= 5);
    // The one where most channels lead the same way, or else the narrowest.
    let columns = (fitting.length ? fitting : options.slice(0, 1)).reduce((a, b) =>
      Math.abs(forward(b)) >= Math.abs(forward(a)) ? b : a,
    );
    // To the right, from the node that paid for them.
    if (forward(columns) < 0) columns = [...columns].reverse();
    const row = new Map<string, number>();
    columns.forEach((names, x) => {
      const middle = (n: string) => {
        const known = peers.get(n)!.flatMap((p) => row.get(p) ?? []);
        return known.length ? known.reduce((a, b) => a + b, 0) / known.length : 0;
      };
      const sorted = [...names].sort((a, b) => middle(a) - middle(b));
      sorted.forEach((n, i) => row.set(n, i - (sorted.length - 1) / 2));
      sorted.forEach((n) => {
        positions[n] = { x: x * COLUMN, y: row.get(n)! * ROW };
        placed.add(n);
      });
    });
    const height = Math.max(...columns.map((c) => c.length));
    for (const n of members) positions[n]!.y += top + ((height - 1) / 2) * ROW;
    top += height * ROW;
    width = Math.max(width, columns.length);
  }
  const rest = lightning.filter((n) => !placed.has(n));
  const across = Math.max(width, Math.ceil(Math.sqrt(rest.length)));
  rest.forEach((n, i) => {
    positions[n] = { x: (i % across) * COLUMN, y: top + Math.floor(i / across) * ROW };
  });
  top += Math.ceil(rest.length / across) * ROW;
  for (const { name, kind } of network.nodes) {
    if (kind === "bitcoind") positions[name] = { x: ((across - 1) * COLUMN) / 2, y: top + 30 };
  }
  return positions;
}

/** Lightning nodes in a staggered, roughly square grid, with bitcoind centred below them. */
export function defaultPosition(network: NetworkState, name: string): Position {
  const lightning = network.nodes.filter((n) => n.kind !== "bitcoind");
  const columns = Math.max(2, Math.ceil(Math.sqrt(lightning.length)));
  const index = lightning.findIndex((n) => n.name === name);
  if (index < 0)
    return { x: (columns - 1) * 200, y: Math.ceil(lightning.length / columns) * 190 + 30 };
  const column = index % columns;
  // The stagger keeps a channel from running straight through the cards between its ends.
  return { x: column * 400, y: Math.floor(index / columns) * 190 + (column % 2) * 40 };
}

/** Positions for a network from a template. `names` has the new name of every node that is left. */
export function templatePositions(
  { node }: Template,
  names: Map<string, string>,
  added: string[],
): Record<string, Position> {
  const at = (column: number, row: number) => ({ x: column * 400, y: row * 95 });
  const columns = Math.max(...node.map((n) => n.at[0])) + 1;
  const below = Math.max(...node.map((n) => n.at[1])) + 2;
  const bitcoind = below + 2 * Math.ceil(added.length / columns);
  return Object.fromEntries([
    ...node.flatMap((n) => {
      const name = names.get(n.name);
      return name ? [[name, at(...n.at)]] : [];
    }),
    ...added.map((name, i) => [name, at(i % columns, below + 2 * Math.floor(i / columns))]),
    ["bitcoind", at((columns - 1) / 2, bitcoind + 0.3)],
  ]);
}

/** The nearest position at or below the wanted one where a card covers no other. */
export function freePosition(wanted: Position, taken: Position[]): Position {
  const covers = ({ x, y }: Position) =>
    taken.some((t) => Math.abs(t.x - x) < 240 && Math.abs(t.y - y) < 145);
  let { y } = wanted;
  while (covers({ x: wanted.x, y })) y += 95;
  return { x: wanted.x, y };
}
