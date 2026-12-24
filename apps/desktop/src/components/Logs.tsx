import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Search } from "lucide-react";
import { followLogs } from "../api";

/** Enough to scroll back through, small enough to stay smooth on a chatty node. */
const MAX_LINES = 2000;

export function Logs({
  network,
  node,
  stopped,
}: {
  network: string;
  node: string;
  stopped: boolean;
}) {
  const [lines, setLines] = useState<string[]>([]);
  const [filter, setFilter] = useState("");
  const view = useRef<HTMLPreElement>(null);
  const pinned = useRef(true);

  // Depends on `stopped` because a node that starts again may have a new container to follow.
  useEffect(() => {
    setLines([]);
    pinned.current = true;
    return followLogs(
      network,
      node,
      (batch) => setLines((all) => [...all, ...batch].slice(-MAX_LINES)),
      (e) => setLines([String(e)]),
    );
  }, [network, node, stopped]);

  useLayoutEffect(() => {
    if (pinned.current) view.current?.scrollTo(0, view.current.scrollHeight);
  }, [lines, filter]);

  const wanted = filter.toLowerCase();
  const shown = wanted ? lines.filter((l) => l.toLowerCase().includes(wanted)) : lines;

  return (
    <div className="flex h-full flex-col">
      <div className="relative shrink-0 border-b border-line">
        <Search size={14} aria-hidden className="absolute top-2 left-3 text-muted" />
        <input
          aria-label="Filter logs"
          placeholder="Filter"
          autoComplete="off"
          spellCheck={false}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          className="h-8 w-full bg-transparent pr-3 pl-9 select-text placeholder:text-muted/70 focus:outline-none"
        />
      </div>
      <pre
        ref={view}
        onScroll={({ currentTarget: el }) => {
          pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="min-h-0 flex-1 cursor-text overflow-auto px-3 py-2 font-mono text-[12px] leading-relaxed whitespace-pre-wrap select-text"
      >
        {shown.length ? (
          shown.join("")
        ) : (
          <span className="text-muted">
            {lines.length ? "No matching lines." : "No output yet."}
          </span>
        )}
      </pre>
    </div>
  );
}
