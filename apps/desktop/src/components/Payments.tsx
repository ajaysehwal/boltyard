import { ArrowRight, Ellipsis, X } from "lucide-react";
import type { Route } from "../bindings/Route";
import { attempt, type Step, stops } from "../graph";
import { useStored } from "../store";
import { Segmented, sats } from "../ui";

const time = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});

/** What a payment was to one node. */
function role({ from, to }: Route, node: string) {
  return from === node ? "Sent" : to === node ? "Received" : "Forwarded";
}

function via(route: Route) {
  const between = [
    ...new Set(
      route.paths.flatMap((path) => stops(path).slice(1, route.complete ? -1 : undefined)),
    ),
  ];
  return between.length ? `via ${between.join(", ")}` : "direct";
}

interface ListProps {
  payments?: Route[];
  /** Says what each payment was to this node. */
  node?: string;
  /** The hash of the picked payment. */
  shown?: string;
  onShow: (hash?: string) => void;
}

const filters = ["all", "failed"] as const;

/** Payments to pick from. The picked one shows the way it went, here and on the canvas. */
export function PaymentList({ payments, node, shown, onShow }: ListProps) {
  const [filter, setFilter] = useStored<(typeof filters)[number]>("payments", "all");
  if (!payments) return <p className="text-muted">Loading…</p>;
  if (!payments.length) return <p className="text-muted">No payments yet.</p>;
  const failed = payments.filter((p) => p.failure);
  const listed = filter === "failed" ? failed : payments;
  return (
    <>
      {(failed.length > 0 || filter === "failed") && (
        <Segmented
          label="Show payments"
          options={filters}
          names={{ failed: `Failed (${failed.length})` }}
          value={filter}
          onChange={(filter) => {
            setFilter(filter);
            // It may not be in the other list, and then nothing could hide its route.
            onShow(undefined);
          }}
        />
      )}
      {!listed.length && <p className="text-muted">No failed payments.</p>}
      <ul className="-mx-2 flex flex-col gap-0.5">
        {listed.map((p) => {
          const selected = p.payment_hash === shown;
          return (
            <li key={p.payment_hash} className={`rounded-md ${selected ? "bg-hover" : ""}`}>
              <button
                type="button"
                aria-expanded={selected}
                title={p.failure?.reason}
                onClick={() => onShow(selected ? undefined : p.payment_hash)}
                className="grid w-full grid-cols-[1fr_auto] gap-x-3 rounded-md px-2 py-1.5 text-left hover:bg-hover"
              >
                <span className="truncate">
                  {p.from} → {p.to}
                </span>
                <span className={`text-right tabular-nums ${p.failure ? "text-muted" : ""}`}>
                  {sats(p.amount_msat / 1000)} sat
                </span>
                <span className="truncate text-muted">
                  {p.failure ? (
                    <>
                      <span className="font-medium text-danger">Failed</span> · {p.failure.reason}
                    </>
                  ) : (
                    [node && role(p, node), via(p)].filter(Boolean).join(", ")
                  )}
                </span>
                <span className="text-right text-muted">{time.format(p.created_at * 1000)}</span>
              </button>
              {selected && <Details route={p} />}
            </li>
          );
        })}
      </ul>
    </>
  );
}

const marks = {
  hop: { icon: ArrowRight, label: "to" },
  failure: { icon: X, label: "failed on the way to" },
  unknown: { icon: Ellipsis, label: "then, not reported how, to" },
} satisfies Record<Exclude<Step["by"], "start">, object>;

function Way({ steps, tone }: { steps: Step[]; tone: string }) {
  return (
    <p className="flex flex-wrap items-center gap-x-1.5 font-semibold">
      {steps.map(({ name, by }, i) => {
        const mark = by === "start" ? undefined : marks[by];
        return (
          <span key={i} className="flex min-w-0 items-center gap-1.5">
            {mark && <mark.icon size={13} aria-label={mark.label} className={`shrink-0 ${tone}`} />}
            <span className="max-w-40 truncate">{name}</span>
          </span>
        );
      })}
    </p>
  );
}

const paidSteps = (path: Route["paths"][number]): Step[] =>
  stops(path).map((name, i) => ({ name, by: i ? "hop" : "start" }));

/** Spells out the way a payment went. */
function Details({ route }: { route: Route }) {
  const { failure, paths, complete } = route;
  return (
    <div className="flex flex-col gap-1 px-2 pt-0.5 pb-2 select-text">
      {failure ? (
        <Way steps={attempt(route)} tone="text-danger" />
      ) : (
        paths.map((path, i) => (
          <div key={i} className="flex flex-wrap items-baseline justify-between gap-x-3">
            <Way steps={paidSteps(path)} tone="text-ok" />
            {paths.length > 1 && (
              <span className="text-muted tabular-nums">
                {sats(path.at(-1)!.amount_msat / 1000)} sat
              </span>
            )}
          </div>
        ))
      )}
      {failure && <p className="text-danger">{failure.reason}.</p>}
      {failure && !complete && paths.length > 0 && (
        <p className="text-muted">Not every node reports the way it went.</p>
      )}
      {!failure && (
        <p className="text-muted tabular-nums">
          Fee {sats(route.fee_msat)} msat
          {paths.length > 1 && `, in ${paths.length} parts`}
          {!complete && `. Waiting for the rest of the way to ${route.to}.`}
        </p>
      )}
    </div>
  );
}
