import { GripVertical, X } from "lucide-react";
import { type PointerEvent, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { NodeKind } from "../bindings/NodeKind";
import { useImages } from "../store";
import { IconButton, KindMark, kinds, offered } from "../ui";

/** How far the pointer moves before a press counts as a drag rather than a click. */
const DRAG_START = 5;

interface Point {
  x: number;
  y: number;
}

interface Props {
  open: boolean;
  /** Whether a dragged node is over the canvas, so the canvas can show it accepts it. */
  onHover: (over: boolean) => void;
  onDrop: (kind: NodeKind, at: Point) => void;
  onPick: (kind: NodeKind) => void;
  onClose: () => void;
}

const overCanvas = ({ x, y }: Point) => !!document.elementFromPoint(x, y)?.closest(".react-flow");

/**
 * Every kind of node, to drag onto the canvas.
 *
 * Uses pointer events because the desktop webview takes native drag and drop for files.
 */
export function NodeTray({ open, onHover, onDrop, onPick, onClose }: Props) {
  const versions = new Map(useImages().data?.map((i) => [i.kind, i.version]));
  const [drag, setDrag] = useState<Point & { kind: NodeKind }>();
  const start = useRef<Point>(undefined);
  const dragged = useRef(false);

  const stop = () => {
    start.current = undefined;
    setDrag(undefined);
    onHover(false);
  };

  const dragging = !!drag;
  useEffect(() => {
    if (!dragging) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      start.current = undefined;
      setDrag(undefined);
      onHover(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dragging, onHover]);

  const onPointerDown = (e: PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    start.current = { x: e.clientX, y: e.clientY };
    dragged.current = false;
  };
  const onPointerMove = (e: PointerEvent, kind: NodeKind) => {
    if (!start.current) return;
    const at = { x: e.clientX, y: e.clientY };
    if (!dragged.current && Math.hypot(at.x - start.current.x, at.y - start.current.y) < DRAG_START)
      return;
    dragged.current = true;
    setDrag({ kind, ...at });
    onHover(overCanvas(at));
  };
  const onPointerUp = (e: PointerEvent, kind: NodeKind) => {
    const at = { x: e.clientX, y: e.clientY };
    if (start.current && dragged.current && overCanvas(at)) onDrop(kind, at);
    stop();
  };

  return (
    <section
      aria-label="Add node"
      inert={!open}
      className={`grid shrink-0 bg-surface transition-[grid-template-rows] duration-200 ${open ? "grid-rows-[1fr]" : "grid-rows-[0fr]"}`}
    >
      <div className="@container overflow-hidden">
        <div className="flex items-center gap-3 border-b border-line px-4 py-3">
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-3">
            {offered.map((kind) => (
              <button
                key={kind}
                type="button"
                onPointerDown={onPointerDown}
                onPointerMove={(e) => onPointerMove(e, kind)}
                onPointerUp={(e) => onPointerUp(e, kind)}
                onPointerCancel={stop}
                // A drag ends with a click too, which must not open the dialog.
                onClick={() => !dragged.current && onPick(kind)}
                onKeyDown={() => {
                  dragged.current = false;
                }}
                className={`flex h-14 w-48 shrink-0 cursor-grab touch-none items-center gap-2.5 rounded-lg border border-line-strong bg-raised pr-3 pl-2 text-left transition-colors hover:bg-hover active:cursor-grabbing ${drag?.kind === kind ? "opacity-50" : ""}`}
              >
                <GripVertical size={15} aria-hidden className="text-muted" />
                <span className="min-w-0 flex-1">
                  <span className="block font-medium whitespace-nowrap">{kinds[kind].label}</span>
                  <span className="block truncate font-mono text-[11px] text-muted">
                    {versions.get(kind)}
                  </span>
                </span>
                <KindMark kind={kind} beside />
              </button>
            ))}
            <p className="ml-1 hidden text-muted @3xl:block">
              Drag onto the canvas, or click to choose a name first.
            </p>
          </div>
          <IconButton icon={X} label="Close" className="mt-3 self-start" onClick={onClose} />
        </div>
      </div>
      {drag &&
        createPortal(
          <div
            style={{ left: drag.x, top: drag.y }}
            className="pointer-events-none fixed z-50 flex h-11 w-48 -translate-1/2 cursor-grabbing items-center justify-between rounded-xl border border-accent bg-surface px-3.5 text-[14px] font-semibold opacity-90 shadow-xl"
          >
            {kinds[drag.kind].label}
            <KindMark kind={drag.kind} beside />
          </div>,
          document.body,
        )}
    </section>
  );
}
