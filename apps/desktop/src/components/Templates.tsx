import { useQuery } from "@tanstack/react-query";
import { Check, Globe, LoaderCircle } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { api } from "../api";
import type { Template } from "../bindings/Template";
import { useSetup } from "../store";
import { kinds } from "../ui";

const plural = (count: number, what: string) => `${count} ${what}${count === 1 ? "" : "s"}`;

export type Start = Template | "empty" | "mutinynet";

/** What a new network can start from. */
export function TemplateCards({ onPick }: { onPick: (start: Start) => void }) {
  const { data, error } = useQuery({
    queryKey: ["templates"],
    queryFn: api.templates,
    staleTime: Number.POSITIVE_INFINITY,
  });
  return (
    <div className="flex max-h-[80vh] flex-col gap-4 overflow-y-auto p-5">
      <Heading title="On this computer">
        A private regtest network. Start with money and open channels, or build it yourself.
      </Heading>
      {error && <p className="text-danger select-text">{String(error)}</p>}
      <ul className="grid grid-cols-2 gap-2.5">
        {data?.map((t, i) => (
          <Card
            key={t.id}
            first={i === 0}
            title={t.title}
            description={t.description}
            detail={`${plural(t.node.length, "node")}, ${plural(t.channel.length, "channel")}`}
            onPick={() => onPick(t)}
          >
            <TemplateMap template={t} />
          </Card>
        ))}
        <Card
          title="Empty network"
          description="Only the nodes. Add money and open channels yourself."
          onPick={() => onPick("empty")}
        />
      </ul>
      <Heading title="On a public test network">
        Real peers and real waiting times. You bring the coins, from a faucet.
      </Heading>
      <ul className="grid grid-cols-2 gap-2.5">
        <Card
          title="Mutinynet"
          description="LDK nodes on a public chain with a block every 30 seconds."
          onPick={() => onPick("mutinynet")}
        >
          <Globe size={26} strokeWidth={1.5} aria-hidden className="text-ldk" />
        </Card>
      </ul>
    </div>
  );
}

function Heading({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div>
      <h3 className="font-semibold">{title}</h3>
      <p className="text-muted">{children}</p>
    </div>
  );
}

interface CardProps {
  title: string;
  description: string;
  detail?: string;
  /** Gets the focus when the dialog opens. */
  first?: boolean;
  onPick: () => void;
  children?: ReactNode;
}

function Card({ title, description, detail, first, onPick, children }: CardProps) {
  return (
    <li className="flex">
      <button
        type="button"
        // The cards can load after the dialog has opened, or before.
        autoFocus={first}
        data-first={first || undefined}
        onClick={onPick}
        className="flex w-full items-center gap-3.5 rounded-lg border border-line bg-raised p-2.5 text-left transition-colors hover:border-line-strong hover:bg-hover"
      >
        <span className="grid h-18 w-26 shrink-0 place-items-center rounded-md border border-line bg-canvas">
          {children ?? (
            <span
              aria-hidden
              className="h-8 w-14 rounded border border-dashed border-line-strong"
            />
          )}
        </span>
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="font-semibold">{title}</span>
          <span className="text-muted">{description}</span>
          {detail && <span className="mt-0.5 text-[12px] text-muted tabular-nums">{detail}</span>}
        </span>
      </button>
    </li>
  );
}

const WIDTH = 104;
const HEIGHT = 72;
const MARGIN = 14;

/** The nodes in their places and the channels between them. */
function TemplateMap({ template: { node, channel } }: { template: Template }) {
  const spread = (axis: 0 | 1, size: number) => {
    const last = Math.max(...node.map((n) => n.at[axis]));
    return (value: number) => (last ? MARGIN + (value / last) * (size - 2 * MARGIN) : size / 2);
  };
  const x = spread(0, WIDTH);
  const y = spread(1, HEIGHT);
  const places = new Map(node.map((n) => [n.name, { x: x(n.at[0]), y: y(n.at[1]) }]));
  return (
    <svg aria-hidden width={WIDTH} height={HEIGHT} viewBox={`0 0 ${WIDTH} ${HEIGHT}`}>
      {channel.map((c, i) => {
        const from = places.get(c.from)!;
        const to = places.get(c.to)!;
        return (
          <line
            key={i}
            x1={from.x}
            y1={from.y}
            x2={to.x}
            y2={to.y}
            strokeWidth={1.5}
            className="stroke-line-strong"
          />
        );
      })}
      {node.map((n) => (
        <circle
          key={n.name}
          cx={places.get(n.name)!.x}
          cy={places.get(n.name)!.y}
          r={4.5}
          fill="currentColor"
          className={kinds[n.kind].color}
        />
      ))}
    </svg>
  );
}

const steps = [
  { step: "starting", label: "Start nodes" },
  { step: "funding", label: "Add money" },
  { step: "opening", label: "Open channels" },
  { step: "announcing", label: "Share routes" },
] as const;

/** What has been done for a network that is being built from a template. */
export function SetupBar({ network }: { network: string }) {
  const progress = useSetup(network);
  const current = steps.findIndex((s) => s.step === progress?.step);
  return (
    <ol
      aria-label={`Building ${network}`}
      className="absolute inset-x-3 top-3 z-10 mx-auto flex w-fit flex-wrap items-center gap-x-5 gap-y-1 rounded-lg border border-line-strong bg-raised px-4 py-2.5 shadow-lg"
    >
      {steps.map(({ step, label }, i) => (
        <li
          key={step}
          aria-current={i === current ? "step" : undefined}
          className={`flex items-center gap-2 whitespace-nowrap ${i === current ? "font-semibold" : "text-muted"}`}
        >
          {i < current ? (
            <Check size={14} aria-label="Done" className="text-ok" />
          ) : i === current ? (
            <LoaderCircle size={14} aria-hidden className="animate-spin text-accent" />
          ) : (
            <span aria-hidden className="mx-1 size-1.5 rounded-full bg-line-strong" />
          )}
          {label}
          {step === "opening" && progress?.step === "opening" && (
            <span className="font-normal text-muted tabular-nums">
              {progress.done} of {progress.total}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}

/** How long a start takes at most when LDK Server is already there. */
const USUAL_START_MS = 10_000;

/** Explains the one start that takes minutes. */
export function FirstBuildNote() {
  const [late, setLate] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), USUAL_START_MS);
    return () => clearTimeout(timer);
  }, []);
  if (!late) return null;
  return (
    <p
      role="status"
      className="absolute inset-x-3 top-3 z-10 mx-auto w-fit max-w-120 rounded-lg border border-line-strong bg-raised px-4 py-2.5 shadow-lg"
    >
      Building LDK Server on this computer, because nobody publishes it yet. This takes about 5
      minutes, and only the first time.
    </p>
  );
}
