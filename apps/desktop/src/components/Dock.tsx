import { ScrollText, SquareTerminal, X } from "lucide-react";
import { lazy, Suspense } from "react";
import type { NodeState } from "../bindings/NodeState";
import { usePreferences } from "../preferences";
import { IconButton, ResizeHandle } from "../ui";
import { Logs } from "./Logs";

// The terminal emulator is large, so it loads when the first terminal opens.
const Terminal = lazy(() => import("./Terminal"));

export interface DockTab {
  type: "logs" | "terminal";
  node: string;
}

export const sameTab = (a: DockTab, b?: DockTab) => a.type === b?.type && a.node === b.node;

interface Props {
  network: string;
  nodes: NodeState[];
  tabs: DockTab[];
  active?: DockTab;
  onActivate: (tab: DockTab) => void;
  onClose: (tab: DockTab) => void;
}

/** Logs and terminals. Every tab stays mounted, so switching never ends a session. */
export function Dock({ network, nodes, tabs, active, onActivate, onClose }: Props) {
  const [{ dockHeight }, update] = usePreferences();
  return (
    <section
      aria-label="Logs and terminals"
      style={{ height: dockHeight }}
      className="relative flex shrink-0 flex-col border-t border-line bg-surface"
    >
      <ResizeHandle
        label="Resize logs and terminals"
        edge="top"
        size={dockHeight}
        min={140}
        max={600}
        onResize={(size) => update({ dockHeight: size })}
      />
      <div className="flex h-9 shrink-0 items-stretch overflow-x-auto border-b border-line">
        {tabs.map((tab) => {
          const selected = sameTab(tab, active);
          const Icon = tab.type === "logs" ? ScrollText : SquareTerminal;
          return (
            <div
              key={`${tab.type}/${tab.node}`}
              className={`flex items-center border-r border-line pr-1 ${selected ? "bg-canvas" : "text-muted"}`}
            >
              <button
                type="button"
                aria-pressed={selected}
                onClick={() => onActivate(tab)}
                className="flex h-full items-center gap-2 pr-1 pl-3 hover:text-text"
              >
                <Icon size={14} strokeWidth={1.75} aria-hidden />
                {tab.node}
                <span className="text-muted">{tab.type}</span>
              </button>
              <IconButton
                icon={X}
                label={`Close ${tab.node} ${tab.type}`}
                className="size-6!"
                onClick={() => onClose(tab)}
              />
            </div>
          );
        })}
      </div>
      {tabs.map((tab) => (
        <div
          key={`${tab.type}/${tab.node}`}
          hidden={!sameTab(tab, active)}
          className="min-h-0 flex-1 bg-canvas"
        >
          {tab.type === "logs" ? (
            <Logs
              network={network}
              node={tab.node}
              stopped={nodes.find((n) => n.name === tab.node)?.status === "stopped"}
            />
          ) : (
            <Suspense>
              <Terminal network={network} node={tab.node} active={sameTab(tab, active)} />
            </Suspense>
          )}
        </div>
      ))}
    </section>
  );
}
