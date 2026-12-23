import type { Channel } from "./bindings/Channel";
import type { NetworkState } from "./bindings/NetworkState";
import type { Route } from "./bindings/Route";
import type { RouteHop } from "./bindings/RouteHop";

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
  const byPubkey = new Map(nodes.flatMap((n) => (n.info ? [[n.info.pubkey, n.name] as const] : [])));
  const seen = new Map<string, number>();
  const result: Link[] = [];
  for (const node of nodes) {
    for (const channel of node.channels) {
      const to = byPubkey.get(channel.peer_pubkey);
      if (!channel.opened_by_us || !to) continue;
      const pair = [node.name, to].sort().join("/");
      const index = seen.get(pair) ?? 0;
      seen.set(pair, index + 1);
      result.push({ id: channel.funding_outpoint ?? channel.id, from: node.name, to, channel, index });
    }
  }
  return result;
}

/** The nodes on a path, from the sender on. */
export const stops = (path: RouteHop[]) => [...path.slice(0, 1).map((h) => h.from), ...path.map((h) => h.to)];

export interface Flow {
  /** Whether the payment went from the node that opened the channel to the other one. */
  forward: boolean;
  amount_msat: number;
}

/** What a payment moved through one channel, or nothing if it went elsewhere. */
export function flow(route: Route, { from, channel }: Link): Flow | undefined {
  const hops = route.paths.flat().filter((h) => h.channel === channel.short_id);
  if (!hops[0]) return undefined;
  return { forward: hops[0].from === from, amount_msat: hops.reduce((sum, h) => sum + h.amount_msat, 0) };
}

/** Lightning nodes in a staggered, roughly square grid, with bitcoind centred below them. */
export function defaultPosition(network: NetworkState, name: string): Position {
  const lightning = network.nodes.filter((n) => n.kind !== "bitcoind");
  const columns = Math.max(2, Math.ceil(Math.sqrt(lightning.length)));
  const index = lightning.findIndex((n) => n.name === name);
  if (index < 0) return { x: (columns - 1) * 200, y: Math.ceil(lightning.length / columns) * 190 + 30 };
  const column = index % columns;
  // The stagger keeps a channel from running straight through the cards between its ends.
  return { x: column * 400, y: Math.floor(index / columns) * 190 + (column % 2) * 40 };
}
