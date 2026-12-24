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

/** The line of a channel. It leaves each card straight, wherever the other card is. */
export function curve(from: Position, to: Position, ends: Ends, index: number) {
  const outward = (side: Side) => (side === "right" ? 1 : -1);
  const reach = (side: Side, distance: number) => {
    const ahead = distance * outward(side);
    return outward(side) * Math.max(60, ahead > 0 ? ahead / 2 : 6 * Math.sqrt(-ahead));
  };
  const start = reach(ends.from, to.x - from.x);
  const end = reach(ends.to, from.x - to.x);
  // Two ends that point away from each other would hide the line behind the cards, so go below them.
  const away = start * (to.x - from.x) < 0 && end * (from.x - to.x) < 0;
  const below = away ? Math.max(0, 160 - Math.abs(to.y - from.y)) : 0;
  // Parallel channels fan out: 0, +1, -1, +2, ...
  const bend = below + (index % 2 ? 1 : -1) * Math.ceil(index / 2) * 56;
  return {
    path: `M${from.x},${from.y} C${from.x + start},${from.y + bend} ${to.x + end},${to.y + bend} ${to.x},${to.y}`,
    middle: {
      x: (from.x + to.x) / 2 + (3 * (start + end)) / 8,
      y: (from.y + to.y) / 2 + bend * 0.75,
    },
  };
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
    taken.some((t) => Math.abs(t.x - x) < 240 && Math.abs(t.y - y) < 125);
  let { y } = wanted;
  while (covers({ x: wanted.x, y })) y += 95;
  return { x: wanted.x, y };
}
