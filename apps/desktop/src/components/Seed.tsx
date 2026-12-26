import { useQuery } from "@tanstack/react-query";
import { Copy, Eye, EyeOff } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import { useCopy } from "../store";
import { Button, Section } from "../ui";

/** The words of a node's wallet. Only asked for when they are wanted, and not kept afterwards. */
export function SeedPhrase({
  network,
  node,
  running,
}: {
  network: string;
  node: string;
  running: boolean;
}) {
  const [open, setOpen] = useState(false);
  const shown = open && running;
  const copy = useCopy();
  const seed = useQuery({
    queryKey: ["seed", network, node],
    queryFn: () => api.seedPhrase(network, node),
    enabled: shown,
    gcTime: 0,
    staleTime: Number.POSITIVE_INFINITY,
  });
  return (
    <Section title="Seed phrase">
      <p className="text-muted">
        Restores the on-chain coins of this node. Its channels are not part of it.
      </p>
      {shown && seed.error && (
        <p className="break-words text-warn select-text">{String(seed.error)}</p>
      )}
      {shown && seed.data && (
        <ol
          aria-label={`Seed phrase of ${node}`}
          className="grid grid-cols-3 gap-x-3 gap-y-1 rounded-md border border-line bg-canvas px-3 py-2 font-mono text-[12px]"
        >
          {seed.data.split(/\s+/).map((word, i) => (
            <li key={i} className="flex gap-2">
              <span aria-hidden className="w-4 text-right text-muted tabular-nums">
                {i + 1}
              </span>
              <span className="select-text">{word}</span>
            </li>
          ))}
        </ol>
      )}
      <div className={`grid gap-2 ${shown && seed.data ? "grid-cols-2" : ""}`}>
        <Button
          icon={shown ? EyeOff : Eye}
          busy={shown && seed.isPending}
          disabled={!running}
          onClick={() => setOpen(!open)}
        >
          {shown ? "Hide" : running ? "Show seed phrase" : "Start this node to see it"}
        </Button>
        {shown && seed.data && (
          <Button icon={Copy} onClick={() => copy("Seed phrase", seed.data)}>
            Copy
          </Button>
        )}
      </div>
    </Section>
  );
}
