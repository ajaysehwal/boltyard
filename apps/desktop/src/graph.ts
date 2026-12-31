import type { Channel } from "./bindings/Channel";
import type { ChannelState } from "./bindings/ChannelState";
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
  /** The sides that were chosen for it, until they are saved. */
  ends?: Ends;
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
  /** The funding outputs that cannot be its own, because they are of other channels. */
  others: string[];
  /** Its own funding output, once it is open. */
  outpoint?: string;
  ends?: Ends;
}

/** Whether a channel is neither being opened nor being closed. */
export const isOpen = ({ state }: Channel) => state === "active" || state === "inactive";

/** Shows channels as closing from the moment that is asked for, before the nodes report it. */
export const withClosing = (known: Link[], closing: string[]): Link[] =>
  closing.length
    ? known.map((l) =>
        closing.includes(l.channel.funding_outpoint ?? "")
          ? { ...l, channel: { ...l.channel, state: "closing" } }
          : l,
      )
    : known;

/**
 * Adds channels that are being opened, until the node that opens them reports them, and gives
 * the reported ones the sides that were chosen.
 */
export function withOpening(known: Link[], opening: Opening[]): Link[] {
  const same = (l: Link, from: string, to: string) => l.from === from && l.to === to;
  const reported = new Map<string, Opening>();
  const fresh = opening.filter((o) => {
    const own = known.find(
      (l) =>
        !o.outpoint &&
        same(l, o.from, o.to) &&
        l.channel.capacity_sat === o.capacity &&
        !reported.has(l.id) &&
        !o.others.includes(l.channel.funding_outpoint ?? ""),
    );
    if (own) reported.set(own.id, o);
    return !own && !o.outpoint;
  });
  const seen = known.map((l) => {
    const done = opening.find((o) => o.outpoint && o.outpoint === l.channel.funding_outpoint);
    const ends = (done ?? reported.get(l.id))?.ends;
    return ends ? { ...l, ends } : l;
  });
  return fresh.reduce(
    (all, { from, to, capacity, ends }, i) => [
      ...all,
      {
        id: `opening/${from}/${to}/${i}`,
        from,
        to,
        index: all.filter((l) => same(l, from, to) || same(l, to, from)).length,
        opening: true,
        ends,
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
    seen,
  );
}

/** The nodes on a path, from the sender on. */
export const stops = (path: RouteHop[]) => [
  ...path.slice(0, 1).map((h) => h.from),
  ...path.map((h) => h.to),
];

/** The nodes that a payment reached or was meant to reach. */
export function touched({ from, to, paths, failure }: Route) {
  const at = failure?.at;
  return new Set([from, to, ...paths.flat().map((h) => h.to), ...(at ? [at.from, at.to] : [])]);
}

export interface Step {
  name: string;
  /** How the payment got here from the step before. */
  by: "start" | "hop" | "failure" | "unknown";
}

/** The way of a payment that failed, up to where it failed and as far as nodes report it. */
export function attempt({ from, to, paths, complete, failure }: Route): Step[] {
  const names = paths[0]?.length ? stops(paths[0]) : [from];
  const steps: Step[] = names.map((name, i) => ({ name, by: i ? "hop" : "start" }));
  const last = names.at(-1);
  const at = failure?.at;
  if (at) {
    if (last !== at.from) steps.push({ name: at.from, by: "unknown" });
    steps.push({ name: at.to, by: "failure" });
  } else if (last !== to) {
    steps.push({ name: to, by: names.length > 1 && !complete ? "unknown" : "failure" });
  }
  return steps;
}

export interface Flow {
  /** Whether the payment went from the node that opened the channel to the other one. */
  forward: boolean;
  amount_msat: number;
  /** A payment that failed was only tried on the way to the channel where it failed. */
  outcome: "paid" | "tried" | "failed";
}

/** What a payment moved through one channel, or nothing if it went elsewhere. */
export function flow(route: Route, { from, channel }: Link): Flow | undefined {
  const at = route.failure?.at;
  if (at && at.channel === channel.short_id)
    return { forward: at.from === from, amount_msat: route.amount_msat, outcome: "failed" };
  const hops = route.paths.flat().filter((h) => h.channel === channel.short_id);
  if (!hops[0]) return undefined;
  return {
    forward: hops[0].from === from,
    amount_msat: hops.reduce((sum, h) => sum + h.amount_msat, 0),
    outcome: route.failure ? "tried" : "paid",
  };
}

export type Balances = Pick<Channel, "local_msat" | "remote_msat">;

export interface Move {
  /** Whether money went from the node that opened the channel to the other one. */
  forward: boolean;
  /** How many channels it went through before this one. */
  step: number;
}

/**
 * The channels that payments went through since these balances, by their ID. Only counts once both
 * sides have changed, so a payment that is on hold has not moved yet, and neither has a changed fee.
 */
export function moves(links: Link[], before: ReadonlyMap<string, Balances>): Map<string, Move> {
  const moved = links.flatMap(({ id, from, to, channel }) => {
    const known = before.get(id);
    if (!known || channel.state !== "active") return [];
    const local = channel.local_msat - known.local_msat;
    const remote = channel.remote_msat - known.remote_msat;
    if (local * remote >= 0) return [];
    const forward = remote > 0;
    return [{ id, forward, source: forward ? from : to, target: forward ? to : from }];
  });
  // Follows the money from the nodes that only paid.
  const reached = new Set(moved.map((m) => m.target));
  const steps = new Map<string, number>(
    moved.flatMap((m) => (reached.has(m.source) ? [] : [[m.source, 0] as const])),
  );
  for (const [node, step] of steps)
    for (const m of moved)
      if (m.source === node && !steps.has(m.target)) steps.set(m.target, step + 1);
  return new Map(
    moved.map(({ id, forward, source }) => [id, { forward, step: steps.get(source) ?? 0 }]),
  );
}

export type Side = "left" | "right";

/** The sides of the two cards that a channel is attached to. */
export interface Ends {
  from: Side;
  to: Side;
}
type End = keyof Ends;

/** The ends that suit two cards best where they are now. */
export function nearestEnds(from: Position, to: Position): Ends {
  const distance = to.x - from.x;
  // Where one is above the other, even in part, the line looks best going round on one side.
  if (Math.abs(distance) <= BESIDE)
    return distance >= 0 ? { from: "right", to: "right" } : { from: "left", to: "left" };
  return distance > 0 ? { from: "right", to: "left" } : { from: "left", to: "right" };
}

const outward = (side: Side) => (side === "right" ? 1 : -1);

/** How far a card reaches above and below a port on it. */
export interface Room {
  above: number;
  below: number;
}

type Cubic = readonly [Position, Position, Position, Position];

/** Whether a line has to go past one card to reach its far side. */
const passes = (distance: number, ends: Ends) =>
  ends.from === ends.to && Math.abs(distance) > BESIDE;

/** Whether a line between two cards has to go around one of them, or both. */
export const detours = (from: Position, to: Position, ends: Ends) => {
  const distance = to.x - from.x;
  if (ends.from === ends.to) return passes(distance, ends);
  return distance * outward(ends.from) <= BESIDE;
};

/** Over or under the card, whichever is nearer, and back into its far side. */
function around(near: Position, far: Position, side: Side, room: Room): Cubic[] {
  const out = outward(side);
  const clear = 24;
  const over = far.y - room.above - clear;
  const under = far.y + room.below + clear;
  const y = Math.abs(near.y - over) <= Math.abs(near.y - under) ? over : under;
  const corner = { x: far.x - out * CARD.width, y };
  const turn = { x: far.x, y };
  const lead = out * Math.max(40, Math.abs(corner.x - near.x) / 2);
  const bend = out * Math.min(70, Math.abs(far.y - y) * 0.66);
  const third = (turn.x - corner.x) / 3;
  return [
    [near, { x: near.x + lead, y: near.y }, { x: corner.x - lead, y }, corner],
    [corner, { x: corner.x + third, y }, { x: turn.x - third, y }, turn],
    [turn, { x: turn.x + bend, y }, { x: far.x + bend, y: far.y }, far],
  ];
}

/** Between two cards, or over or under both, for ends that point away from each other. */
function outside(from: Position, to: Position, ends: Ends, rooms: Record<End, Room>): Cubic[] {
  const clear = 24;
  const tops = [from.y - rooms.from.above, to.y - rooms.to.above] as const;
  const bottoms = [from.y + rooms.from.below, to.y + rooms.to.below] as const;
  const between = [Math.min(...bottoms), Math.max(...tops)] as const;
  const levels = [Math.min(...tops) - clear, Math.max(...bottoms) + clear];
  if (between[1] - between[0] > clear) levels.push((between[0] + between[1]) / 2);
  const detour = (y: number) => Math.abs(from.y - y) + Math.abs(to.y - y);
  const y = levels.reduce((a, b) => (detour(b) < detour(a) ? b : a));
  // Between the cards it slopes a little, as far as the space there allows, or else it looks stiff.
  const slack = y > between[0] && y < between[1] ? (between[1] - between[0]) / 2 - clear / 2 : 0;
  const drop = Math.sign(to.y - from.y) * Math.min(slack, Math.abs(to.x - from.x) * 0.13);
  const [start, end] = [
    { x: from.x, y: y - drop },
    { x: to.x, y: y + drop },
  ];
  /** How far the line swings out beside a card, and where that is on the slope. */
  const swing = (port: Position, side: Side, { x, y }: Position) => {
    const out = outward(side) * Math.min(110, 24 + Math.abs(port.y - y) * 0.7);
    return [
      { x: port.x + out, y: port.y },
      { x: x + out, y: y + (to.x === from.x ? 0 : (out * 2 * drop) / (to.x - from.x)) },
    ] as const;
  };
  const [leave, left] = swing(from, ends.from, start);
  const [enter, right] = swing(to, ends.to, end);
  const third = { x: (end.x - start.x) / 3, y: (end.y - start.y) / 3 };
  return [
    [from, leave, left, start],
    [
      start,
      { x: start.x + third.x, y: start.y + third.y },
      { x: end.x - third.x, y: end.y - third.y },
      end,
    ],
    [end, right, enter, to],
  ];
}

function direct(from: Position, to: Position, ends: Ends): Cubic {
  const height = Math.abs(to.y - from.y);
  if (ends.from === ends.to) {
    // Goes round on one side, and bulges with its height, so that it clears what is between.
    const out = outward(ends.from);
    const x = Math.max(from.x * out, to.x * out) * out + out * (48 + height * 0.2);
    return [from, { x, y: from.y }, { x, y: to.y }, to];
  }
  const reach = (side: Side, distance: number) => {
    const ahead = distance * outward(side);
    return outward(side) * Math.max(60, ahead > 0 ? ahead / 2 : 6 * Math.sqrt(-ahead));
  };
  const start = reach(ends.from, to.x - from.x);
  const end = reach(ends.to, from.x - to.x);
  // Two ends that point away from each other would hide the line behind the cards, so go below them.
  const away = start * (to.x - from.x) < 0 && end * (from.x - to.x) < 0;
  const below = away ? Math.max(0, 180 - height) : 0;
  return [from, { x: from.x + start, y: from.y + below }, { x: to.x + end, y: to.y + below }, to];
}

/**
 * The line of a channel. It leaves each card straight, wherever the other card is. With the room
 * the cards take, it also goes around one that is in the way.
 */
export function curve(from: Position, to: Position, ends: Ends, rooms?: Record<End, Room>) {
  let parts: Cubic[] = [direct(from, to, ends)];
  const across = (to.x - from.x) * outward(ends.from);
  if (rooms && ends.from !== ends.to && across < 0) parts = outside(from, to, ends, rooms);
  else if (rooms && passes(to.x - from.x, ends)) {
    const forward = (to.x - from.x) * outward(ends.to) > 0;
    parts = forward
      ? around(from, to, ends.to, rooms.to)
      : around(to, from, ends.from, rooms.from)
          .map(([a, b, c, d]): Cubic => [d, c, b, a])
          .reverse();
  }
  return {
    path:
      `M${from.x},${from.y}` +
      parts.map(([, b, c, d]) => ` C${b.x},${b.y} ${c.x},${c.y} ${d.x},${d.y}`).join(""),
    /** The point at a share of the way, from 0 to 1. */
    at: (share: number): Position => {
      const part = Math.min(parts.length - 1, Math.floor(share * parts.length));
      const [a, b, c, d] = parts[part]!;
      const t = share * parts.length - part;
      const mix = (axis: "x" | "y") =>
        (1 - t) ** 3 * a[axis] +
        3 * (1 - t) ** 2 * t * b[axis] +
        3 * (1 - t) * t ** 2 * c[axis] +
        t ** 3 * d[axis];
      return { x: mix("x"), y: mix("y") };
    },
  };
}

/** The size of a card. It grows with the channels on it, but never into the row below. */
export const CARD = { width: 224, height: 106 };
/** Up to this distance, two cards are above each other rather than side by side. */
const BESIDE = CARD.width + 20;
const TALLEST = 172;
/** Space between two ports, and at both ends of a side. */
const GAP = 22;
const INSET = 8;

/** Where a channel is attached to a card. */
export interface Port {
  /** The channel. */
  id: string;
  side: Side;
  /** From the top of the card to the middle of the port. */
  y: number;
  state: ChannelState;
  /** Whether this node opened the channel. */
  opener: boolean;
}

/** What the channels of a node need on its card. */
export interface Card {
  height: number;
  ports: Port[];
  /** Where the next channel can start on each side. */
  free: Record<Side, number>;
}

export const emptyCard: Card = {
  height: CARD.height,
  ports: [],
  free: { left: CARD.height / 2, right: CARD.height / 2 },
};

/** Where on a line its label can be, the best first. */
const SPOTS = [0.5, 0.44, 0.56, 0.38, 0.62, 0.32, 0.68];

export interface Drawing {
  cards: Record<string, Card>;
  /** The room both cards of each channel take around its ports. */
  rooms: Map<string, Record<End, Room>>;
  /** How far along its line the label of each channel is, from 0 to 1. */
  labels: Map<string, number>;
}

/**
 * Gives every channel a port of its own on both cards, in the order of where they lead, and a spot
 * for its label where it covers as little as possible.
 */
export function draw(
  links: Link[],
  spots: Record<string, Position>,
  endsOf: (link: Link) => Ends,
): Drawing {
  const sides = new Map<string, { link: Link; end: "from" | "to"; order: number }[]>();
  for (const link of links) {
    const ends = endsOf(link);
    for (const end of ["from", "to"] as const) {
      const here = spots[link[end]]!;
      const there = spots[link[end === "from" ? "to" : "from"]]!;
      const past = passes(there.x - here.x, ends);
      const loops = ends.from === ends.to && !past;
      const below = there.y > here.y;
      // Whether it goes over or under the card it has to go past, seen from either end.
      const [near, far] =
        there.x > here.x === (ends[end] === "right") ? [here, there] : [there, here];
      const detour = past ? (near.y > far.y ? 100 : -100) : 0;
      // Lines that go round stay outside of all others. Several between two cards must not cross.
      const order =
        there.y +
        detour +
        (loops ? (below ? 1e6 : -1e6) : 0) +
        link.index * (loops && below ? -0.01 : 0.01);
      const key = `${link[end]}/${ends[end]}`;
      sides.set(key, [...(sides.get(key) ?? []), { link, end, order }]);
    }
  }
  const cards: Record<string, Card> = {};
  for (const name of Object.keys(spots)) {
    const left = sides.get(`${name}/left`) ?? [];
    const right = sides.get(`${name}/right`) ?? [];
    // One more than there are channels, so that a new one always has a place to start.
    const most = Math.max(left.length, right.length) + 1;
    const gap = Math.min(GAP, (TALLEST - 2 * INSET) / most);
    const height = Math.max(CARD.height, Math.ceil(most * gap + 2 * INSET));
    const at = (i: number, count: number) => height / 2 + (i - count / 2) * gap;
    const ports = (side: Side, all: typeof left) =>
      all
        .sort((a, b) => a.order - b.order)
        .map(({ link, end }, i) => ({
          id: link.id,
          side,
          y: at(i, all.length),
          state: link.channel.state,
          opener: end === "from",
        }));
    cards[name] = {
      height,
      ports: [...ports("left", left), ...ports("right", right)],
      free: { left: at(left.length, left.length), right: at(right.length, right.length) },
    };
  }

  const anchor = (name: string, id: string): Position => {
    const port = cards[name]!.ports.find((p) => p.id === id)!;
    const { x, y } = spots[name]!;
    return { x: x + (port.side === "right" ? CARD.width : 0), y: y + port.y };
  };
  const roomOf = (name: string, id: string): Room => {
    const { height, ports } = cards[name]!;
    const { y } = ports.find((p) => p.id === id)!;
    return { above: y, below: height - y };
  };
  const rooms = new Map(
    links.map((l) => [l.id, { from: roomOf(l.from, l.id), to: roomOf(l.to, l.id) }]),
  );
  const curves = links.map((l) =>
    curve(anchor(l.from, l.id), anchor(l.to, l.id), endsOf(l), rooms.get(l.id)),
  );
  const traces = curves.map((line) => Array.from({ length: 21 }, (_, i) => line.at(i / 20)));
  const near = (a: Position, b: Position, x: number, y: number) =>
    Math.abs(a.x - b.x) < x && Math.abs(a.y - b.y) < y;
  const boxes = Object.entries(spots).map(([name, { x, y }]) => ({
    x: x + CARD.width / 2,
    y: y + cards[name]!.height / 2,
    height: cards[name]!.height,
  }));
  const taken: Position[] = [];
  const labels = new Map<string, number>();
  links.forEach(({ id }, i) => {
    /** How bad a spot is: covering things is worse than being far from the middle. */
    const cost = (t: number) => {
      const at = curves[i]!.at(t);
      const covered =
        taken.filter((l) => near(l, at, 84, 28)).length +
        boxes.filter((b) => near(b, at, CARD.width / 2 + 34, b.height / 2 + 14)).length;
      const crossed = traces.filter((t, j) => j !== i && t.some((p) => near(p, at, 30, 12))).length;
      return covered * 10 + crossed + Math.abs(t - 0.5);
    };
    const label = SPOTS.reduce((a, b) => (cost(b) < cost(a) ? b : a));
    labels.set(id, label);
    taken.push(curves[i]!.at(label));
  });
  return { cards, rooms, labels };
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
