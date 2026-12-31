import {
  Background,
  type Connection,
  type ConnectionLineComponentProps,
  ConnectionMode,
  ControlButton,
  Controls,
  type Edge,
  EdgeLabelRenderer,
  type EdgeProps,
  Handle,
  type Node,
  type NodeProps,
  Panel,
  Position as HandlePosition,
  ReactFlow,
  type ReactFlowInstance,
  useNodesState,
} from "@xyflow/react";
import { Globe, LayoutGrid, Tag, Users, X } from "lucide-react";
import {
  createContext,
  memo,
  type MouseEvent,
  type Ref,
  type SVGProps,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ChannelState } from "../bindings/ChannelState";
import type { NetworkState } from "../bindings/NetworkState";
import type { NodeState } from "../bindings/NodeState";
import type { Route } from "../bindings/Route";
import {
  arrange,
  type Balances,
  type Card,
  CARD,
  curve,
  defaultPosition,
  detours,
  draw,
  emptyCard,
  type Ends,
  type Flow,
  flow as flowOf,
  freePosition,
  type Link,
  links,
  type Move,
  moves,
  nearestEnds,
  type Opening,
  type Position,
  type Room,
  type Side,
  touched,
  withClosing,
  withOpening,
} from "../graph";
import { endsKey, layoutKey } from "../layout";
import { usePreferences } from "../preferences";
import { useStored } from "../store";
import { CashuLogo, KindMark, StatusDot, sats, short } from "../ui";
import { TorIcon } from "./TorIcon";

type NodeCardType = Node<{ state: NodeState; card: Card; faded: boolean }, "card">;
type ChannelEdgeType = Edge<
  {
    link: Link;
    ends: Ends;
    rooms: Record<keyof Ends, Room>;
    label: number;
    /** What the picked payment moved through it. */
    flow?: Flow;
    faded: boolean;
    named: boolean;
    pulse?: Pulse;
  },
  "channel"
>;

/** A payment on its way through a channel. Shown once, with a new key for each. */
interface Pulse extends Move {
  key: number;
}

/** What lines and labels do when they are used. */
const Events = createContext<Pick<Props, "onSelect" | "onMenu">>({
  onSelect: () => {},
  onMenu: () => {},
});

const HANDLE = 10;
const sides = ["left", "right"] as const;
/** Half of a card and some space beside it, from where a new channel lands on the free port there. */
const AROUND = 24;
const landing = { left: "land-left", right: "land-right" } as const;
const sideOf = (handle: string): Side => (handle.endsWith("left") ? "left" : "right");

/** Every port of a card. React Flow needs them before the card is drawn for the first time. */
const handlesOf = ({ height, ports, free }: Card) => [
  ...[...ports, ...sides.map((side) => ({ id: side, side, y: free[side] }))].map(
    ({ id, side, y }) => ({
      id: id as string,
      type: "source" as const,
      position: side as HandlePosition,
      x: (side === "right" ? CARD.width : 0) - HANDLE / 2,
      y: y - HANDLE / 2,
      width: HANDLE,
      height: HANDLE,
    }),
  ),
  ...sides.map((side) => ({
    id: landing[side],
    type: "source" as const,
    position: side as HandlePosition,
    x: side === "right" ? CARD.width / 2 : -AROUND,
    y: 0,
    width: CARD.width / 2 + AROUND,
    height,
  })),
];

/** The colour of a channel, on its line and its ports. */
const colors = {
  active: "var(--accent)",
  inactive: "var(--muted)",
  pending: "var(--warn)",
  closing: "var(--muted)",
} satisfies Record<ChannelState, string>;

const NodeCard = memo(({ data: { state, card, faded }, selected }: NodeProps<NodeCardType>) => {
  const { name, kind, status } = state;
  const lightning = kind !== "bitcoind";
  const mintDown = status === "running" && !state.cashu_running;
  const mintTitle = mintDown ? "Its Cashu mint is not running" : "Backs a Cashu mint";
  const hubDown = status === "running" && !state.lndhub_running;
  const hubTitle = hubDown ? "Its LNDhub is not running" : "Has an LNDhub with accounts";
  return (
    <div
      style={{ width: CARD.width, height: card.height }}
      className={`rounded-xl border bg-surface transition-[border-color,box-shadow,opacity] ${faded ? "opacity-40" : ""} ${selected ? "border-accent ring-3 ring-accent/20" : "border-line-strong shadow-sm hover:shadow-md"} ${status === "stopped" ? "text-muted" : ""}`}
    >
      <div className="flex h-11 items-center gap-2.5 px-4">
        <StatusDot status={status} />
        <span className="flex-1 truncate text-[14px] font-semibold">{name}</span>
        {state.cashu && (
          <span role="img" aria-label={mintTitle} title={mintTitle} className="relative">
            <CashuLogo className="size-4.5" />
            {mintDown && (
              <span className="absolute -right-1 -bottom-1 size-2.5 rounded-full border-2 border-surface bg-warn" />
            )}
          </span>
        )}
        {state.lndhub && (
          <span role="img" aria-label={hubTitle} title={hubTitle} className="relative">
            <Users size={16} aria-hidden className="text-muted" />
            {hubDown && (
              <span className="absolute -right-1 -bottom-1 size-2.5 rounded-full border-2 border-surface bg-warn" />
            )}
          </span>
        )}
        {state.tunnel && (
          <span role="img" aria-label="Has a public address" title="Has a public address">
            <Globe size={14} aria-hidden className="text-accent" />
          </span>
        )}
        {state.tor && (
          <span role="img" aria-label="Has an onion address" title="Has an onion address">
            <TorIcon size={17} aria-hidden />
          </span>
        )}
        <KindMark kind={kind} />
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-y-0.5 border-t border-line px-4 py-2.5 tabular-nums">
        <dt className="text-muted">{lightning ? "Lightning" : "Height"}</dt>
        <dd className="text-right">
          {lightning ? sats(state.balance.lightning_sat) : (state.block_height ?? "–")}
        </dd>
        <dt className="text-muted">On-chain</dt>
        <dd className="text-right">{sats(state.balance.onchain_sat)}</dd>
      </dl>
      {status === "running" &&
        lightning &&
        sides.map((side) => (
          <Handle
            key={side}
            id={landing[side]}
            type="source"
            position={side as HandlePosition}
            isConnectableStart={false}
            aria-hidden
            className="landing"
            style={{ [side]: -AROUND, width: CARD.width / 2 + AROUND }}
          />
        ))}
      {card.ports.map((port) => (
        <Handle
          key={port.id}
          id={port.id}
          type="source"
          position={port.side as HandlePosition}
          isConnectable={false}
          title={port.opener ? "Opened from here" : "Opened to here"}
          className={`port ${port.opener ? "opener" : ""}`}
          style={{ top: port.y, color: colors[port.state] }}
        />
      ))}
      {lightning &&
        sides.map((side) => (
          <Handle
            key={side}
            id={side}
            type="source"
            position={side as HandlePosition}
            isConnectable={status === "running"}
            title="Drag to a dot on another node to open a channel"
            aria-label="Drag to open a channel"
            className={status === "running" ? "free" : "invisible"}
            style={{ top: card.free[side] }}
          />
        ))}
    </div>
  );
});

const flowStyle = {
  paid: { stroke: "var(--ok)", label: "border-ok text-ok" },
  tried: { stroke: "var(--danger)", label: "border-danger text-danger" },
  failed: { stroke: "var(--danger)", label: "border-danger bg-danger text-canvas" },
} satisfies Record<Flow["outcome"], { stroke: string; label: string }>;

const dashes = {
  active: {},
  inactive: { strokeDasharray: "2 6" },
  pending: { strokeDasharray: "6 6", className: "opening" },
  closing: { strokeDasharray: "6 6" },
} satisfies Record<ChannelState, SVGProps<SVGPathElement>>;

/** How long a payment takes through a channel, and when it enters the next one. */
const PULSE_MS = 700;
const STEP_MS = 520;

/** Lines start in the middle of a port, but React Flow counts from its outside. */
const edgeOf = (x: number, side: Side) => x + (side === "right" ? -HANDLE / 2 : HANDLE / 2);

const ChannelEdge = memo(
  ({ sourceX, sourceY, targetX, targetY, data, selected }: EdgeProps<ChannelEdgeType>) => {
    const { onSelect, onMenu } = useContext(Events);
    const [hovered, setHovered] = useState(false);
    if (!data) return null;
    const { link, ends, rooms, label, flow, faded, named, pulse } = data;
    const { channel, from, to, opening } = link;
    const start = { x: edgeOf(sourceX, ends.from), y: sourceY };
    const end = { x: edgeOf(targetX, ends.to), y: targetY };
    const { path, at } = curve(start, end, ends, rooms);
    const middle = at(label);
    const hover = {
      onPointerEnter: () => setHovered(true),
      onPointerLeave: () => setHovered(false),
    };
    const open = selected || hovered;
    const underway = { pending: "Opening", closing: "Closing", active: "", inactive: "" }[
      channel.state
    ];
    // The label reads like the canvas: from the left card to the right one, or from top to bottom.
    const flipped = Math.abs(start.x - end.x) > CARD.width / 2 ? start.x > end.x : start.y > end.y;
    const balances = [channel.local_msat / 1000, channel.remote_msat / 1000];
    if (flipped) balances.reverse();
    const share = channel.capacity_sat ? (100 * balances[0]!) / channel.capacity_sat : 0;
    return (
      <>
        <path
          d={path}
          className="react-flow__edge-interaction"
          fill="none"
          strokeOpacity={0}
          strokeWidth={20}
          {...hover}
        />
        {flow ? (
          <>
            <path
              d={path}
              fill="none"
              stroke={flowStyle[flow.outcome].stroke}
              strokeOpacity={0.3}
              strokeWidth={4}
              pointerEvents="none"
            />
            {flow.outcome !== "failed" && (
              <path
                d={path}
                fill="none"
                stroke={flowStyle[flow.outcome].stroke}
                strokeWidth={4}
                strokeLinecap="round"
                strokeDasharray="6 8"
                pointerEvents="none"
                className="route-flow"
                // The path is drawn from the opener, so a payment to them runs backwards.
                style={{ animationDirection: flow.forward ? "normal" : "reverse" }}
              />
            )}
          </>
        ) : (
          <>
            {open && (
              <path
                d={path}
                fill="none"
                stroke={colors[channel.state]}
                strokeOpacity={0.18}
                strokeWidth={14}
                strokeLinecap="round"
                pointerEvents="none"
              />
            )}
            <path
              d={path}
              fill="none"
              stroke={colors[channel.state]}
              strokeWidth={2.5}
              strokeLinecap="round"
              opacity={faded && !open ? 0.25 : 1}
              pointerEvents="none"
              {...dashes[channel.state]}
            />
          </>
        )}
        {pulse && (
          <path
            key={pulse.key}
            d={path}
            pathLength={1}
            className="payment"
            fill="none"
            stroke="var(--ok)"
            strokeWidth={4.5}
            strokeLinecap="round"
            pointerEvents="none"
            style={{
              animationDuration: `${PULSE_MS}ms`,
              animationDelay: `${pulse.step * STEP_MS}ms`,
              // The path is drawn from the opener, so a payment to them runs backwards.
              animationDirection: pulse.forward ? "normal" : "reverse",
            }}
          />
        )}
        {(open || named || flow || underway) && (
          <EdgeLabelRenderer>
            <button
              type="button"
              disabled={opening}
              aria-pressed={!!selected}
              aria-label={`Channel ${from} to ${to}, ${sats(channel.capacity_sat)} sat, ${opening ? "opening" : channel.state}`}
              title={opening ? undefined : `${from} → ${to}, ${sats(channel.capacity_sat)} sat`}
              onClick={() => onSelect({ type: "channel", id: link.id })}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                if (!opening) onMenu({ type: "channel", id: link.id }, pointOf(e));
              }}
              {...hover}
              // Above the edges, which React Flow raises to 1000 when an attached node is selected.
              style={{
                zIndex: open ? 1002 : 1001,
                transform: `translate(-50%, -50%) translate(${middle.x}px, ${middle.y}px)`,
              }}
              className={`nodrag nopan pointer-events-auto absolute flex h-6 items-center gap-2 rounded-full border px-2.5 text-[11px] whitespace-nowrap tabular-nums shadow-sm ${flow?.outcome === "failed" ? "" : "bg-surface"} ${flow ? `font-semibold ${flowStyle[flow.outcome].label}` : open ? "border-accent" : "border-line-strong"} ${!flow && channel.state !== "active" ? "text-muted" : ""} ${faded && !open ? "opacity-40" : ""}`}
            >
              {flow?.outcome === "failed" ? (
                <span className="flex items-center gap-1">
                  <X size={12} strokeWidth={3} aria-hidden />
                  Failed here
                </span>
              ) : flow ? (
                `${sats(flow.amount_msat / 1000)} sat`
              ) : underway ? (
                `${underway} ${short(channel.capacity_sat)}`
              ) : open ? (
                <>
                  {sats(balances[0]!)}
                  <span aria-hidden className="h-1 w-8 overflow-hidden rounded-full bg-muted/35">
                    <span
                      className={`block h-full ${channel.state === "active" ? "bg-accent" : "bg-muted"}`}
                      style={{ width: `${share}%` }}
                    />
                  </span>
                  {sats(balances[1]!)}
                </>
              ) : (
                short(channel.capacity_sat)
              )}
            </button>
          </EdgeLabelRenderer>
        )}
      </>
    );
  },
);

/** Follows the pointer while a channel is dragged, and lands on the free port it is near. */
function NewChannel({
  fromX,
  fromY,
  fromPosition,
  toX,
  toY,
  fromNode,
  toNode,
  toHandle,
  connectionStatus,
}: ConnectionLineComponentProps<NodeCardType>) {
  const side = fromPosition as Side;
  const from = { x: fromX, y: fromY };
  const lands = connectionStatus === "valid" && toNode && toHandle?.id;
  const to = lands ? sideOf(lands) : toX > from.x ? "left" : "right";
  const end = { x: toX, y: toY };
  if (lands) {
    const { x, y } = toNode.internals.positionAbsolute;
    end.x = x + (to === "right" ? CARD.width : 0);
    end.y = y + toNode.data.card.free[to];
  }
  const roomOf = ({ data: { card } }: typeof fromNode, at: Side): Room => ({
    above: card.free[at],
    below: card.height - card.free[at],
  });
  const rooms = lands ? { from: roomOf(fromNode, side), to: roomOf(toNode, to) } : undefined;
  const { path } = curve(from, end, { from: side, to }, rooms);
  return (
    <path
      d={path}
      fill="none"
      stroke="var(--accent)"
      strokeWidth={2.5}
      strokeLinecap="round"
      strokeDasharray={lands ? undefined : "6 6"}
    />
  );
}

/** The keyboard's menu key reports no position, so use the middle of what has the focus. */
function pointOf(e: MouseEvent): Position {
  if (e.clientX || e.clientY) return { x: e.clientX, y: e.clientY };
  const box = e.currentTarget.getBoundingClientRect();
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

const nodeTypes = { card: NodeCard };
const edgeTypes = { channel: ChannelEdge };

export interface Selection {
  type: "node" | "channel";
  id: string;
}

export interface CanvasHandle {
  /** Where a point on the screen is on the canvas. */
  locate: (screen: Position) => Position;
  /** Decides where a node that does not exist yet will appear. */
  reserve: (name: string, center: Position) => void;
  /** Puts a node that is about to be renamed where it is now. */
  follow: (from: string, to: string) => void;
  /** Frees the place of a name that is no longer used. */
  forget: (name: string) => void;
}

interface Props {
  ref: Ref<CanvasHandle>;
  network: NetworkState;
  selection?: Selection;
  /** The payment picked in the list. Everything it did not touch fades. */
  route?: Route;
  onSelect: (selection?: Selection) => void;
  /** Channels that are being opened. */
  opening: Opening[];
  /** The funding outputs of channels that are being closed. */
  closing: string[];
  onConnect: (from: string, to: string, ends: Ends) => void;
  onMenu: (target: Selection, at: Position) => void;
}

const fit = { padding: "10%", maxZoom: 1.1 } as const;
/** Space kept between what is selected and the edge of the canvas. */
const MARGIN = 24;
const SNAP: [number, number] = [8, 8];

/** Where the cards are, except that a card being dragged counts as being where it was. */
function useSpots(nodes: NodeCardType[]) {
  const spots = useRef<Record<string, Position>>({});
  if (!nodes.some((n) => n.dragging)) {
    const known = spots.current;
    const moved = nodes.some(
      ({ id, position: { x, y } }) => known[id]?.x !== x || known[id]?.y !== y,
    );
    if (moved || Object.keys(known).length !== nodes.length)
      spots.current = Object.fromEntries(nodes.map((n) => [n.id, n.position]));
  }
  return spots.current;
}

/** Payments to show, noticed by the balances they changed. So it does not matter who made them. */
function usePulses(channels: Link[]) {
  const before = useRef(new Map<string, Balances>());
  const count = useRef(0);
  const [pulses, setPulses] = useState<ReadonlyMap<string, Pulse>>(new Map());
  useEffect(() => {
    const moved = moves(channels, before.current);
    // Of a payment that has changed only one side so far, the balances from before still count.
    before.current = new Map(
      channels.flatMap(({ id, channel }) => {
        if (channel.state !== "active") return [];
        const known = moved.has(id) ? undefined : before.current.get(id);
        return [[id, known ?? channel]];
      }),
    );
    if (!moved.size) return;
    const key = ++count.current;
    const fresh = [...moved].map(([id, move]) => [id, { ...move, key }] as const);
    setPulses((all) => new Map([...all, ...fresh]));
  }, [channels]);
  useEffect(() => {
    if (!pulses.size) return;
    // Otherwise lines that come back into view would show them again.
    const last = Math.max(...[...pulses.values()].map((p) => p.step));
    const timer = setTimeout(() => setPulses(new Map()), last * STEP_MS + PULSE_MS + 100);
    return () => clearTimeout(timer);
  }, [pulses]);
  return pulses;
}

const same = (a: Card, b: Card) => JSON.stringify(a) === JSON.stringify(b);

export function Canvas({
  ref,
  network,
  selection,
  route,
  opening,
  closing,
  onSelect,
  onConnect,
  onMenu,
}: Props) {
  const [layout, setLayout] = useStored<Record<string, Position>>(layoutKey(network.name), {});
  /** Chosen once for each channel, so that a line stays where it is while a node moves. */
  const [ends, setEnds] = useStored<Record<string, Ends>>(endsKey(network.name), {});
  const [{ grid, amounts }, update] = usePreferences();
  const flow = useRef<ReactFlowInstance<NodeCardType, ChannelEdgeType>>(null);
  const [nodes, setNodes, onNodesChange] = useNodesState<NodeCardType>([]);
  const [connecting, setConnecting] = useState(false);
  const spots = useSpots(nodes);
  const frameRef = useRef<HTMLDivElement>(null);

  // Both cards have to be on the canvas already.
  const channels = useMemo(
    () =>
      withOpening(withClosing(links(network), closing), opening).filter(
        (l) => spots[l.from] && spots[l.to],
      ),
    [network, opening, closing, spots],
  );
  const endsOf = useCallback(
    (link: Link) => ends[link.id] ?? link.ends ?? nearestEnds(spots[link.from]!, spots[link.to]!),
    [ends, spots],
  );
  useEffect(() => {
    // Before the funding output is known, the ID can still change.
    const fresh = channels.filter((l) => l.channel.funding_outpoint && !ends[l.id]);
    if (!fresh.length) return;
    setEnds((all) => ({ ...all, ...Object.fromEntries(fresh.map((l) => [l.id, endsOf(l)])) }));
  }, [channels, ends, endsOf, setEnds]);

  useImperativeHandle(ref, () => ({
    locate: (screen) => flow.current?.screenToFlowPosition(screen) ?? screen,
    reserve: (name, center) =>
      setLayout((all) => ({
        ...all,
        // Default positions depend on the number of nodes, so pin the others where they are now.
        ...Object.fromEntries((flow.current?.getNodes() ?? []).map((n) => [n.id, n.position])),
        [name]: { x: center.x - CARD.width / 2, y: center.y - CARD.height / 2 },
      })),
    follow: (from, to) => {
      const node = flow.current?.getNode(from);
      if (node) setLayout((all) => ({ ...all, [to]: node.position }));
    },
    forget: (name) => setLayout(({ [name]: _, ...rest }) => rest),
  }));

  const tidy = () => {
    const positions = arrange(network);
    setLayout(positions);
    setEnds(
      Object.fromEntries(
        links(network).map((l) => [l.id, nearestEnds(positions[l.from]!, positions[l.to]!)]),
      ),
    );
    setNodes((all) => all.map((n) => ({ ...n, position: positions[n.id] ?? n.position })));
    requestAnimationFrame(() => flow.current?.fitView({ ...fit, duration: 200 }));
  };

  /** Moves a line to better sides once a card is dropped where it would have to go around one. */
  const untangle = (moved: Record<string, Position>) => {
    const at = { ...spots, ...moved };
    const better = channels
      .filter((l) => l.channel.funding_outpoint && (moved[l.from] || moved[l.to]))
      .filter((l) => detours(at[l.from]!, at[l.to]!, endsOf(l)))
      .map((l) => [l.id, nearestEnds(at[l.from]!, at[l.to]!)]);
    if (better.length) setEnds((all) => ({ ...all, ...Object.fromEntries(better) }));
  };

  // Only changes once a card is dropped, so that moving one redraws only the lines attached to it.
  const drawing = useMemo(() => draw(channels, spots, endsOf), [channels, spots, endsOf]);

  useEffect(() => {
    const onWay = route && touched(route);
    setNodes((current) => {
      const previous = new Map(current.map((n) => [n.id, n]));
      const placed = new Map(
        network.nodes.flatMap(({ name }) => {
          const position = previous.get(name)?.position ?? layout[name];
          return position ? [[name, position] as const] : [];
        }),
      );
      const place = (name: string) => {
        const position =
          placed.get(name) ?? freePosition(defaultPosition(network, name), [...placed.values()]);
        placed.set(name, position);
        return position;
      };
      return network.nodes.map((state) => {
        const known = previous.get(state.name);
        const faded = !!onWay && !onWay.has(state.name);
        const fresh = drawing.cards[state.name] ?? emptyCard;
        // The same objects as before if nothing changed, so that the card is not drawn again.
        const card = known && same(known.data.card, fresh) ? known.data.card : fresh;
        const data =
          known?.data.state === state && known.data.card === card && known.data.faded === faded
            ? known.data
            : { state, card, faded };
        return {
          ...known,
          id: state.name,
          type: "card",
          // Known in advance, so that cards outside the window count when everything is fitted in.
          measured: { width: CARD.width, height: card.height },
          handles: data.card === known?.data.card ? known.handles : handlesOf(card),
          position: place(state.name),
          selected: selection?.type === "node" && selection.id === state.name,
          data,
        };
      });
    });
  }, [network, layout, selection, route, drawing, setNodes]);

  // Default positions depend on the number of nodes, so they are only good until that changes.
  const names = nodes.map((n) => n.id).join("/");
  useEffect(() => {
    const placed = nodes.map((n) => [n.id, n.position] as const);
    if (names) setLayout((all) => ({ ...Object.fromEntries(placed), ...all }));
  }, [names, setLayout]);

  const pulses = usePulses(channels);
  const edges = useMemo<ChannelEdgeType[]>(
    () =>
      channels.map((link) => {
        const flow = route && flowOf(route, link);
        const ends = endsOf(link);
        const picked = selection?.type === "node" ? selection.id : undefined;
        const attached = link.from === picked || link.to === picked;
        // Bitcoin Core has no channels, so picking it changes nothing.
        const apart =
          !!picked && !attached && channels.some((l) => [l.from, l.to].includes(picked));
        return {
          id: link.id,
          type: "channel",
          source: link.from,
          target: link.to,
          sourceHandle: link.id,
          targetHandle: link.id,
          selected: selection?.type === "channel" && selection.id === link.id,
          data: {
            link,
            ends,
            rooms: drawing.rooms.get(link.id)!,
            label: drawing.labels.get(link.id)!,
            flow,
            named: amounts || attached,
            faded: route ? !flow : apart,
            pulse: pulses.get(link.id),
          },
        };
      }),
    [channels, drawing, endsOf, amounts, selection, route, pulses],
  );
  // The panel that opens for a selection can cover it, so move the canvas just enough to show it.
  const picked = selection && `${selection.type}/${selection.id}`;
  const latest = useRef({ channels, spots, selection });
  latest.current = { channels, spots, selection };
  useEffect(() => {
    if (!picked) return;
    const frame = requestAnimationFrame(() => {
      const { channels, spots, selection } = latest.current;
      const link = channels.find((l) => l.id === selection?.id);
      const cards = (link ? [link.from, link.to] : [selection!.id]).flatMap((n) => spots[n] ?? []);
      const canvas = frameRef.current?.getBoundingClientRect();
      if (!flow.current || !canvas || !cards.length) return;
      const { x, y, zoom } = flow.current.getViewport();
      const shift = (axis: "x" | "y", size: number, offset: number, room: number) => {
        const start = Math.min(...cards.map((c) => c[axis])) * zoom + offset - MARGIN;
        const end = (Math.max(...cards.map((c) => c[axis])) + size) * zoom + offset + MARGIN;
        return start < 0 ? -start : Math.min(0, Math.max(room - end, -start));
      };
      const by = {
        x: shift("x", CARD.width, x, canvas.width),
        y: shift("y", CARD.height, y, canvas.height),
      };
      if (by.x || by.y)
        flow.current.setViewport({ x: x + by.x, y: y + by.y, zoom }, { duration: 200 });
    });
    return () => cancelAnimationFrame(frame);
  }, [picked]);

  const events = useMemo(() => ({ onSelect, onMenu }), [onSelect, onMenu]);
  const ready = network.nodes.filter((n) => n.kind !== "bitcoind" && n.status === "running");

  return (
    <Events value={events}>
      <ReactFlow
        ref={frameRef}
        className={connecting ? "connecting" : undefined}
        connectionLineComponent={NewChannel}
        // Raised lines would cover the dots they end in.
        elevateEdgesOnSelect={false}
        connectionRadius={0}
        connectOnClick={false}
        isValidConnection={({ source, target }) => source !== target}
        onConnectStart={() => setConnecting(true)}
        onConnectEnd={() => setConnecting(false)}
        edgesFocusable={false}
        snapToGrid
        snapGrid={SNAP}
        nodes={nodes}
        edges={edges}
        nodeTypes={nodeTypes}
        edgeTypes={edgeTypes}
        connectionMode={ConnectionMode.Loose}
        onInit={(instance) => {
          flow.current = instance;
        }}
        onNodesChange={(changes) => {
          onNodesChange(changes);
          // Several cards can move at once, and the arrow keys move them too.
          const moved = changes
            .getByType("position")
            .flatMap((c) => (c.position && !c.dragging ? [[c.id, c.position] as const] : []));
          if (!moved.length) return;
          setLayout((all) => ({ ...all, ...Object.fromEntries(moved) }));
          untangle(Object.fromEntries(moved));
        }}
        onNodeClick={(_, node) => onSelect({ type: "node", id: node.id })}
        onEdgeClick={(_, edge) =>
          edge.data?.link.opening || onSelect({ type: "channel", id: edge.id })
        }
        onNodeContextMenu={(e, node) => {
          e.preventDefault();
          onMenu({ type: "node", id: node.id }, pointOf(e));
        }}
        onEdgeContextMenu={(e, edge) => {
          e.preventDefault();
          if (!edge.data?.link.opening) onMenu({ type: "channel", id: edge.id }, pointOf(e));
        }}
        onPaneContextMenu={(e) => e.preventDefault()}
        onPaneClick={() => onSelect(undefined)}
        onConnect={({ source, target, sourceHandle, targetHandle }: Connection) => {
          if (source === target) return;
          onConnect(source, target, { from: sideOf(sourceHandle!), to: sideOf(targetHandle!) });
        }}
        deleteKeyCode={null}
        fitView
        fitViewOptions={fit}
        minZoom={0.2}
        maxZoom={2}
        onlyRenderVisibleElements
        proOptions={{ hideAttribution: true }}
      >
        {grid && <Background gap={24} size={1.5} />}
        <Controls showInteractive={false} orientation="horizontal">
          <ControlButton title="Arrange nodes" aria-label="Arrange nodes" onClick={tidy}>
            <LayoutGrid style={{ fill: "none" }} />
          </ControlButton>
          <ControlButton
            title="Show the capacity of every channel"
            aria-label="Show the capacity of every channel"
            aria-pressed={amounts}
            onClick={() => update({ amounts: !amounts })}
          >
            <Tag style={{ fill: "none" }} />
          </ControlButton>
        </Controls>
        {!channels.length && ready.length > 1 && (
          <Panel position="bottom-center" className="pointer-events-none text-muted">
            Drag from a dot on one node to a dot on another to open a channel.
          </Panel>
        )}
      </ReactFlow>
    </Events>
  );
}
