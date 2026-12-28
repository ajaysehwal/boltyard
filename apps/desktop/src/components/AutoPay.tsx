import { ArrowLeftRight, Pause, Play, X } from "lucide-react";
import { useEffect, useState } from "react";
import { api } from "../api";
import type { AutoPay } from "../bindings/AutoPay";
import type { AutoPayTally } from "../bindings/AutoPayTally";
import { useAction, useStored } from "../store";
import { interval, units } from "../time";
import { Amount, Button, IconButton, Section, Select, sats, Shrinking } from "../ui";

const LONGEST = 24 * 60 * 60;
/** Long enough to finish typing a number before it is used. */
const SETTLE_MS = 600;

/** `null` stands for every node, including those that are added later. */
type Chosen = string[] | null;
interface Settings {
  every: number;
  min: number;
  max: number;
  from: Chosen;
  to: Chosen;
}

const settingsOf = ({ every, min_sat, max_sat, from, to }: AutoPay): Settings => ({
  every,
  min: min_sat,
  max: max_sat,
  from: from?.length ? from : null,
  to: to?.length ? to : null,
});

const packed = ({ every, min, max, from, to }: Settings): AutoPay => ({
  every,
  min_sat: min,
  max_sat: max,
  ...(from && { from }),
  ...(to && { to }),
});

/** What keeps payments from being made with these settings, if anything. */
export function problemOf({ every, min, max, from, to }: Settings, nodes: string[]) {
  const receivers = to ?? nodes;
  if (!(from ?? nodes).some((f) => receivers.some((t) => t !== f)))
    return "Choose a node that pays and another one that is paid.";
  if (!min || !max) return "Enter amounts of at least 1 sat.";
  if (min > max) return "The smallest amount is larger than the largest.";
  if (!every) return "Enter at least 1 second.";
  if (every > LONGEST) return "Choose 24 hours or less.";
}

export const useAutoPay = () => useAction(api.setAutoPay);

/** The toolbar's button. It also shows that automatic payments are on, and that they work. */
export function AutoPayButton({
  payments,
  tally,
  open,
  shrinks,
  disabled,
  onClick,
}: {
  payments: AutoPay | null;
  tally: AutoPayTally | null;
  open: boolean;
  /** Whether it may give up its text in a narrow window. */
  shrinks: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  const label = payments
    ? `Sending a payment every ${interval(payments.every)}`
    : "Send payments automatically";
  return (
    <Button
      icon={ArrowLeftRight}
      tone={payments ? "accent" : undefined}
      aria-label={label}
      title={label}
      aria-expanded={open}
      disabled={disabled}
      onClick={onClick}
      className="tabular-nums aria-expanded:bg-hover"
    >
      {payments ? `${sats(tally?.paid ?? 0)} paid` : <Shrinking when={shrinks}>Payments</Shrinking>}
    </Button>
  );
}

interface Props {
  network: string;
  /** Names of the Lightning nodes. */
  nodes: string[];
  /** What is saved with the network. `null` while there are no automatic payments. */
  payments: AutoPay | null;
  tally: AutoPayTally | null;
  onClose: () => void;
}

export function AutoPayPanel({ network, nodes, payments, tally, onClose }: Props) {
  // Kept for the next time, because turning the payments off removes them from the network.
  const [last, setLast] = useStored("auto-payments", { every: 5, min: 1000, max: 50_000 });
  const [settings, setSettings] = useState<Settings>(() =>
    payments ? settingsOf(payments) : { ...last, from: null, to: null },
  );
  const [unit, setUnit] = useState(
    () => units.find(({ seconds }) => settings.every % seconds === 0)!.seconds,
  );
  const { pending, run } = useAutoPay();
  const running = !!payments;
  const problem = problemOf(settings, nodes);

  const change = (part: Partial<Settings>) => {
    const next = { ...settings, ...part };
    setSettings(next);
    const { every, min, max } = next;
    if (!problemOf(next, nodes)) setLast({ every, min, max });
  };

  // Changes apply while payments are being made, without a button for it.
  const wanted = problem ? undefined : JSON.stringify(packed(settings));
  const [applied, setApplied] = useState(wanted);
  useEffect(() => {
    if (!running || !wanted || wanted === applied) return;
    const timer = setTimeout(() => {
      setApplied(wanted);
      run([network, JSON.parse(wanted) as AutoPay]);
    }, SETTLE_MS);
    return () => clearTimeout(timer);
  }, [running, wanted, applied, network, run]);

  const start = () => {
    setApplied(wanted);
    run([network, packed(settings)]);
  };

  return (
    <>
      <header className="flex items-center gap-2.5 border-b border-line py-2.5 pr-2.5 pl-4">
        <h2 className="flex-1 truncate text-[15px] font-semibold">Automatic payments</h2>
        <IconButton icon={X} label="Close panel" onClick={onClose} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <form
          className="flex flex-col gap-4 border-b border-line p-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (!running && !problem) start();
          }}
        >
          <Nodes
            label="From"
            nodes={nodes}
            chosen={settings.from}
            onChange={(from) => change({ from })}
          />
          <Nodes label="To" nodes={nodes} chosen={settings.to} onChange={(to) => change({ to })} />
          <div className="grid grid-cols-2 gap-3">
            <Amount label="At least" value={settings.min} onChange={(min) => change({ min })} />
            <Amount label="At most" value={settings.max} onChange={(max) => change({ max })} />
          </div>
          <div className="grid grid-cols-2 gap-3">
            <Amount
              label="One payment every"
              unit=""
              value={settings.every / unit}
              onChange={(count) => change({ every: count * unit })}
            />
            <Select
              label="Unit"
              value={unit}
              onChange={(e) => {
                const next = Number(e.target.value);
                setUnit(next);
                change({ every: (settings.every / unit) * next });
              }}
            >
              {units.map(({ name, seconds }) => (
                <option key={name} value={seconds}>
                  {name}s
                </option>
              ))}
            </Select>
          </div>
          <p role="status" className={problem ? "text-danger" : "text-muted"}>
            {problem ??
              "Saved with the network. Payments pause while the network is stopped or the app is closed."}
          </p>
          {running ? (
            <Button icon={Pause} busy={pending} onClick={() => run([network, null])}>
              Stop payments
            </Button>
          ) : (
            <Button variant="primary" type="submit" icon={Play} busy={pending} disabled={!!problem}>
              Start payments
            </Button>
          )}
        </form>
        {(running || tally) && <Tally tally={tally} running={running} />}
      </div>
    </>
  );
}

function Nodes({
  label,
  nodes,
  chosen,
  onChange,
}: {
  label: string;
  nodes: string[];
  chosen: Chosen;
  onChange: (chosen: Chosen) => void;
}) {
  const picked = chosen ?? nodes;
  const toggle = (node: string) => {
    const next = nodes.filter((n) => (n === node ? !picked.includes(n) : picked.includes(n)));
    onChange(next.length === nodes.length ? null : next);
  };
  return (
    <fieldset className="flex min-w-0 flex-col gap-1.5">
      <legend className="mb-1.5 text-muted">{label}</legend>
      <div className="flex flex-wrap gap-1.5">
        {nodes.map((node) => (
          <button
            key={node}
            type="button"
            aria-pressed={picked.includes(node)}
            onClick={() => toggle(node)}
            className="h-7 max-w-full truncate rounded-md border border-line-strong px-2.5 text-muted transition-colors hover:bg-hover aria-pressed:border-accent aria-pressed:bg-accent/10 aria-pressed:text-text"
          >
            {node}
          </button>
        ))}
      </div>
    </fieldset>
  );
}

function Tally({ tally, running }: { tally: AutoPayTally | null; running: boolean }) {
  const { paid, skipped, failed, last } = tally ?? { paid: 0, skipped: 0, failed: 0, last: null };
  const numbers = [
    { label: "Paid", value: paid, tone: "text-ok" },
    { label: "Skipped", value: skipped, tone: "text-warn" },
    { label: "Failed", value: failed, tone: "text-danger" },
  ];
  return (
    <Section title={running ? "So far" : "Last time"}>
      <dl className="grid grid-cols-3 gap-3 tabular-nums">
        {numbers.map(({ label, value, tone }) => (
          <div key={label}>
            <dt className="text-muted">{label}</dt>
            <dd className={`text-[18px] font-semibold ${value ? tone : ""}`}>{sats(value)}</dd>
          </div>
        ))}
      </dl>
      {last && (
        <p className="break-words select-text">
          {last.from} → {last.to}, {sats(last.amount_sat)} sat
          {last.outcome !== "paid" && (
            <span className={last.outcome === "failed" ? "text-danger" : "text-muted"}>
              {last.outcome === "failed" ? " failed: " : " skipped: "}
              {last.reason}
            </span>
          )}
        </p>
      )}
    </Section>
  );
}
