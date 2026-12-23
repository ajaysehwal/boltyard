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
  Position as Side,
  ReactFlow,
  type ReactFlowInstance,
  useNodesState,
} from "@xyflow/react";
import { Globe, LayoutGrid } from "lucide-react";
import { memo, type Ref, useEffect, useImperativeHandle, useMemo, useRef } from "react";
import type { NetworkState } from "../bindings/NetworkState";
import type { NodeState } from "../bindings/NodeState";
import { defaultPosition, type Link, links, type Position } from "../graph";
import { usePreferences } from "../preferences";
import { useStored } from "../store";
import { KindMark, StatusDot, sats } from "../ui";
import { TorIcon } from "./TorIcon";

type NodeCardType = Node<{ state: NodeState }, "card">;
type ChannelEdgeType = Edge<{ link: Link }, "channel">;

const NodeCard = memo(({ data: { state }, selected }: NodeProps<NodeCardType>) => {
  const lightning = state.kind !== "bitcoind";
  return (
    <div
      className={`w-56 rounded-xl border bg-surface transition-shadow ${selected ? "border-accent ring-3 ring-accent/20" : "border-line-strong shadow-sm hover:shadow-md"} ${state.status === "stopped" ? "text-muted" : ""}`}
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
        <dd className="text-right">{lightning ? sats(state.balance.lightning_sat) : (state.block_height ?? "–")}</dd>
        <dt className="text-muted">On-chain</dt>
        <dd className="text-right">{sats(state.balance.onchain_sat)}</dd>
      </dl>
      {lightning && <Handle id="left" type="source" position={Side.Left} aria-label="Drag to open a channel" />}
      {lightning && <Handle id="right" type="source" position={Side.Right} aria-label="Drag to open a channel" />}
    </div>
  );
});

/** A channel drawn as its own balance: the bright part is what the opener can still send. */
const ChannelEdge = memo(({ sourceX, sourceY, targetX, targetY, sourcePosition, data, selected }: EdgeProps<ChannelEdgeType>) => {
  if (!data) return null;
  const { channel, index } = data.link;
  // Fan parallel channels out: 0, +1, -1, +2, ...
  const bend = (index % 2 ? 1 : -1) * Math.ceil(index / 2) * 56;
  const reach = Math.max(60, Math.abs(targetX - sourceX) / 2) * (sourcePosition === Side.Left ? -1 : 1);
  const sameSide = Math.sign(targetX - sourceX) !== Math.sign(reach);
  const targetReach = sameSide ? reach : -reach;
  const path = `M${sourceX},${sourceY} C${sourceX + reach},${sourceY + bend} ${targetX + targetReach},${targetY + bend} ${targetX},${targetY}`;
  const middle = {
    x: (sourceX + targetX) / 2 + (3 * (reach + targetReach)) / 8,
    y: (sourceY + targetY) / 2 + bend * 0.75,
  };
  const total = channel.local_msat + channel.remote_msat;
  const share = total ? channel.local_msat / total : 0;
  const active = channel.state === "active";
  return (
    <>
      <path d={path} className="react-flow__edge-interaction" fill="none" strokeOpacity={0} strokeWidth={18} />
      <path d={path} fill="none" stroke="var(--muted)" strokeOpacity={0.45} strokeWidth={selected ? 5 : 3} strokeDasharray={active ? undefined : "5 5"} />
      {active && (
        <path d={path} fill="none" stroke="var(--accent)" strokeWidth={selected ? 5 : 3} pathLength={1} strokeDasharray={`${share} 1`} />
      )}
      <EdgeLabelRenderer>
        <div
          // Above the edges, which React Flow raises to 1000 when an attached node is selected.
          style={{ zIndex: 1001, transform: `translate(-50%, -50%) translate(${middle.x}px, ${middle.y}px)` }}
          className={`absolute rounded-full border bg-surface px-2 py-0.5 text-[11px] tabular-nums ${selected ? "border-accent" : "border-line-strong"}`}
        >
          {active ? sats(channel.capacity_sat) : channel.state}
        </div>
      </EdgeLabelRenderer>
    </>
  );
});

/** The size of a node card, for centring one on a point. */
const CARD = { width: 224, height: 106 };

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
  onSelect: (selection?: Selection) => void;
  onConnect: (from: string, to: string) => void;
  onMenu: (node: string, at: Position) => void;
}

export function Canvas({ ref, network, selection, onSelect, onConnect, onMenu }: Props) {
  const [layout, setLayout] = useStored<Record<string, Position>>(`layout/${network.name}`, {});
  const [{ grid }] = usePreferences();
  const flow = useRef<ReactFlowInstance<NodeCardType, ChannelEdgeType>>(null);
  const [nodes, setNodes, onNodesChange] = useNodesState<NodeCardType>([]);

  useEffect(() => {
    setNodes((current) => {
      const previous = new Map(current.map((n) => [n.id, n]));
      return network.nodes.map((state) => ({
        ...previous.get(state.name),
        id: state.name,
        type: "card",
        position: previous.get(state.name)?.position ?? layout[state.name] ?? defaultPosition(network, state.name),
        selected: selection?.type === "node" && selection.id === state.name,
        data: { state },
      }));
    });
  }, [network, layout, selection, setNodes]);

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
    setNodes((all) => all.map((n) => ({ ...n, position: defaultPosition(network, n.id) })));
    requestAnimationFrame(() => flow.current?.fitView({ padding: 0.25, maxZoom: 1.1, duration: 200 }));
  };

  const edges = useMemo<ChannelEdgeType[]>(() => {
    const x = new Map(nodes.map((n) => [n.id, n.position.x]));
    return links(network).map((link) => {
      const rightward = (x.get(link.to) ?? 0) >= (x.get(link.from) ?? 0);
      const stacked = Math.abs((x.get(link.to) ?? 0) - (x.get(link.from) ?? 0)) < 120;
      return {
        id: link.id,
        type: "channel",
        source: link.from,
        target: link.to,
        sourceHandle: rightward ? "right" : "left",
        targetHandle: rightward !== stacked ? "left" : "right",
        selected: selection?.type === "channel" && selection.id === link.id,
        data: { link },
      };
    });
  }, [network, nodes, selection]);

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
        onMenu(node.id, e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : { x: card.x + card.width / 2, y: card.y + card.height / 2 });
      }}
      onPaneContextMenu={(e) => e.preventDefault()}
      onPaneClick={() => onSelect(undefined)}
      onConnect={({ source, target }: Connection) => source !== target && onConnect(source, target)}
      deleteKeyCode={null}
      fitView
      fitViewOptions={{ padding: 0.25, maxZoom: 1.1 }}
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
