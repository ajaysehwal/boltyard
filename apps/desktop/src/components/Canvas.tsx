import {
  Background,
  type Connection,
  ConnectionMode,
  ControlButton,
  Controls,
  type Edge,
  EdgeLabelRenderer,
  type EdgeProps,
  Handle,
  type Node,
  type NodeProps,
  Position as HandlePosition,
  ReactFlow,
  type ReactFlowInstance,
  useNodesState,
} from "@xyflow/react";
import { Globe, LayoutGrid } from "lucide-react";
import {
  memo,
  type Ref,
  type SVGProps,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
} from "react";
import type { ChannelState } from "../bindings/ChannelState";
import type { NetworkState } from "../bindings/NetworkState";
import type { NodeState } from "../bindings/NodeState";
import type { Route } from "../bindings/Route";
import {
  curve,
  defaultPosition,
  type Ends,
  type Flow,
  flow as flowOf,
  freePosition,
  type Link,
  links,
  nearestEnds,
  type Position,
  type Side,
} from "../graph";
import { endsKey, layoutKey } from "../layout";
import { usePreferences } from "../preferences";
import { useStored } from "../store";
import { KindMark, StatusDot, sats } from "../ui";
import { TorIcon } from "./TorIcon";

type NodeCardType = Node<{ state: NodeState; faded: boolean }, "card">;
type ChannelEdgeType = Edge<{ link: Link; flow?: Flow; faded: boolean; ends: Ends }, "channel">;

/** The size of every node card. Fixed, so that lines can be drawn to a card before it is measured. */
const CARD = { width: 224, height: 106 };
const HANDLE = 10;

const handles = [HandlePosition.Left, HandlePosition.Right].map((position) => ({
  id: position,
  type: "source" as const,
  position,
  x: (position === HandlePosition.Right ? CARD.width : 0) - HANDLE / 2,
  y: (CARD.height - HANDLE) / 2,
  width: HANDLE,
  height: HANDLE,
}));

const NodeCard = memo(({ data: { state, faded }, selected }: NodeProps<NodeCardType>) => {
  const lightning = state.kind !== "bitcoind";
  return (
    <div
      style={CARD}
      className={`rounded-xl border bg-surface transition ${faded ? "opacity-40" : ""} ${selected ? "border-accent ring-3 ring-accent/20" : "border-line-strong shadow-sm hover:shadow-md"} ${state.status === "stopped" ? "text-muted" : ""}`}
    >
      <div className="flex h-11 items-center gap-2.5 px-3.5">
        <StatusDot status={state.status} />
        <span className="flex-1 truncate text-[14px] font-semibold">{state.name}</span>
        {state.tunnel && (
          <span role="img" aria-label="Has a public address" title="Has a public address">
            <Globe size={14} aria-hidden className="text-accent" />
          </span>
        )}
        {state.tor && (
          <span role="img" aria-label="Has an onion address" title="Has an onion address">
            <TorIcon size={14} aria-hidden className="text-accent" />
          </span>
        )}
        <KindMark kind={state.kind} />
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-y-0.5 border-t border-line px-3.5 py-2.5 tabular-nums">
        <dt className="text-muted">{lightning ? "Lightning" : "Height"}</dt>
        <dd className="text-right">
          {lightning ? sats(state.balance.lightning_sat) : (state.block_height ?? "–")}
        </dd>
        <dt className="text-muted">On-chain</dt>
        <dd className="text-right">{sats(state.balance.onchain_sat)}</dd>
      </dl>
      {lightning && (
        <Handle
          id="left"
          type="source"
          position={HandlePosition.Left}
          aria-label="Drag to open a channel"
        />
      )}
      {lightning && (
        <Handle
          id="right"
          type="source"
          position={HandlePosition.Right}
          aria-label="Drag to open a channel"
        />
      )}
    </div>
  );
});

/** What each state of a channel looks like. One line has one colour, and the panel shows the balance. */
const lines = {
  active: { stroke: "var(--accent)" },
  inactive: { stroke: "var(--muted)", strokeDasharray: "2 7" },
  pending: { stroke: "var(--warn)", strokeDasharray: "7 7" },
} satisfies Record<ChannelState, SVGProps<SVGPathElement>>;

const ChannelEdge = memo(
  ({ sourceX, sourceY, targetX, targetY, data, selected }: EdgeProps<ChannelEdgeType>) => {
    if (!data) return null;
    const { flow, faded, ends } = data;
    const { channel, index } = data.link;
    const { path, middle } = curve(
      { x: sourceX, y: sourceY },
      { x: targetX, y: targetY },
      ends,
      index,
    );
    const label = flow
      ? { text: `${sats(flow.amount_msat / 1000)} sat`, look: "border-ok font-semibold text-ok" }
      : {
          text: channel.state === "pending" ? "pending" : sats(channel.capacity_sat),
          look: `${selected ? "border-accent" : "border-line-strong"} ${channel.state === "active" ? "" : "text-muted"}`,
        };
    return (
      <>
        <path
          d={path}
          className="react-flow__edge-interaction"
          fill="none"
          strokeOpacity={0}
          strokeWidth={18}
        />
        {flow ? (
          <>
            <path d={path} fill="none" stroke="var(--ok)" strokeOpacity={0.3} strokeWidth={4} />
            <path
              d={path}
              fill="none"
              stroke="var(--ok)"
              strokeWidth={4}
              strokeLinecap="round"
              strokeDasharray="6 8"
              className="route-flow"
              // The path is drawn from the opener, so a payment to them runs backwards.
              style={{ animationDirection: flow.forward ? "normal" : "reverse" }}
            />
          </>
        ) : (
          <path
            d={path}
            fill="none"
            strokeLinecap="round"
            strokeWidth={selected ? 5 : 3}
            opacity={faded ? 0.25 : 1}
            {...lines[channel.state]}
          />
        )}
        <EdgeLabelRenderer>
          <div
            // Above the edges, which React Flow raises to 1000 when an attached node is selected.
            style={{
              zIndex: 1001,
              transform: `translate(-50%, -50%) translate(${middle.x}px, ${middle.y}px)`,
            }}
            className={`absolute rounded-full border bg-surface px-2 py-0.5 text-[11px] tabular-nums ${label.look} ${faded ? "opacity-40" : ""}`}
          >
            {label.text}
          </div>
        </EdgeLabelRenderer>
      </>
    );
  },
);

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
  /** A payment to show. Everything it did not touch fades. */
  route?: Route;
  onSelect: (selection?: Selection) => void;
  onConnect: (from: string, to: string) => void;
  onMenu: (node: string, at: Position) => void;
}

/** Where the ends of a channel are kept until it has an ID. */
const plan = (from: string, to: string) => `${from}/${to}`;

export function Canvas({ ref, network, selection, route, onSelect, onConnect, onMenu }: Props) {
  const [layout, setLayout] = useStored<Record<string, Position>>(layoutKey(network.name), {});
  /** Chosen once for each channel, so that moving a node never moves a line to its other side. */
  const [ends, setEnds] = useStored<Record<string, Ends>>(endsKey(network.name), {});
  const [{ grid }] = usePreferences();
  const flow = useRef<ReactFlowInstance<NodeCardType, ChannelEdgeType>>(null);
  const [nodes, setNodes, onNodesChange] = useNodesState<NodeCardType>([]);

  useEffect(() => {
    const touched =
      route && new Set([route.from, route.to, ...route.paths.flat().map((h) => h.to)]);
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
        const faded = !!touched && !touched.has(state.name);
        return {
          ...known,
          id: state.name,
          type: "card",
          // Known in advance, so that cards outside the window count when everything is fitted in.
          measured: known?.measured ?? CARD,
          handles: state.kind === "bitcoind" ? undefined : handles,
          position: place(state.name),
          selected: selection?.type === "node" && selection.id === state.name,
          // The same object as before if nothing changed, so that the card is not drawn again.
          data:
            known?.data.state === state && known.data.faded === faded
              ? known.data
              : { state, faded },
        };
      });
    });
  }, [network, layout, selection, route, setNodes]);

  const channels = useMemo(() => links(network), [network]);
  const endsOf = useCallback(
    ({ id, from, to }: Link) => {
      const place = (name: string) => layout[name] ?? defaultPosition(network, name);
      return ends[id] ?? ends[plan(from, to)] ?? nearestEnds(place(from), place(to));
    },
    [ends, layout, network],
  );
  useEffect(() => {
    // Before the funding output is known, the ID can still change.
    const fresh = channels.filter((l) => l.channel.funding_outpoint && !ends[l.id]);
    if (!fresh.length) return;
    setEnds((all) => {
      const next = { ...all };
      for (const link of fresh) {
        next[link.id] = endsOf(link);
        delete next[plan(link.from, link.to)];
      }
      return next;
    });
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

  const arrange = () => {
    setLayout({});
    setEnds({});
    setNodes((all) => all.map((n) => ({ ...n, position: defaultPosition(network, n.id) })));
    requestAnimationFrame(() =>
      flow.current?.fitView({ padding: "10%", maxZoom: 1.1, duration: 200 }),
    );
  };

  // Independent of where the cards are, so that moving one redraws only the lines attached to it.
  const edges = useMemo<ChannelEdgeType[]>(
    () =>
      channels.map((link) => {
        const flow = route && flowOf(route, link);
        const sides = endsOf(link);
        return {
          id: link.id,
          type: "channel",
          source: link.from,
          target: link.to,
          sourceHandle: sides.from,
          targetHandle: sides.to,
          selected: selection?.type === "channel" && selection.id === link.id,
          data: { link, flow, faded: !!route && !flow, ends: sides },
        };
      }),
    [channels, endsOf, selection, route],
  );

  return (
    <ReactFlow
      nodes={nodes}
      edges={edges}
      nodeTypes={nodeTypes}
      edgeTypes={edgeTypes}
      connectionMode={ConnectionMode.Loose}
      onInit={(instance) => {
        flow.current = instance;
      }}
      onNodesChange={onNodesChange}
      onNodeDragStop={(_, node) => setLayout((all) => ({ ...all, [node.id]: node.position }))}
      onNodeClick={(_, node) => onSelect({ type: "node", id: node.id })}
      onEdgeClick={(_, edge) => onSelect({ type: "channel", id: edge.id })}
      onNodeContextMenu={(e, node) => {
        e.preventDefault();
        // The keyboard's menu key reports no position, so use the middle of the card.
        const card = e.currentTarget.getBoundingClientRect();
        onMenu(
          node.id,
          e.clientX || e.clientY
            ? { x: e.clientX, y: e.clientY }
            : { x: card.x + card.width / 2, y: card.y + card.height / 2 },
        );
      }}
      onPaneContextMenu={(e) => e.preventDefault()}
      onPaneClick={() => onSelect(undefined)}
      onConnect={({ source, target, sourceHandle, targetHandle }: Connection) => {
        if (source === target) return;
        setEnds((all) => ({
          ...all,
          [plan(source, target)]: { from: sourceHandle as Side, to: targetHandle as Side },
        }));
        onConnect(source, target);
      }}
      deleteKeyCode={null}
      fitView
      fitViewOptions={{ padding: "10%", maxZoom: 1.1 }}
      minZoom={0.2}
      maxZoom={2}
      onlyRenderVisibleElements
    >
      {grid && <Background gap={24} size={1.25} />}
      <Controls showInteractive={false} orientation="horizontal">
        <ControlButton title="Arrange nodes" aria-label="Arrange nodes" onClick={arrange}>
          <LayoutGrid style={{ fill: "none" }} />
        </ControlButton>
      </Controls>
    </ReactFlow>
  );
}
