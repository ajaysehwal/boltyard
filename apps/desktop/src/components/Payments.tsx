import { ArrowRight, Ellipsis, X } from "lucide-react";
import type { Route } from "../bindings/Route";
import { attempt, type Step, stops } from "../graph";
import { useStored } from "../store";
import { IconButton, Segmented, sats } from "../ui";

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
  if (!route.paths.length) return "route not reported";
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
  shown?: Route;
  onShow: (route?: Route) => void;
}

const filters = ["all", "failed"] as const;

/** Payments to pick from. The canvas shows the way the picked one went. */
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
          onChange={setFilter}
        />
      )}
      {!listed.length && <p className="text-muted">No failed payments.</p>}
      <ul className="-mx-2 flex flex-col gap-0.5">
        {listed.map((p) => {
          const selected = p.payment_hash === shown?.payment_hash;
          return (
            <li key={p.payment_hash}>
              <button
                type="button"
                aria-pressed={selected}
                title={p.failure?.reason}
                onClick={() => onShow(selected ? undefined : p)}
                className={`grid w-full grid-cols-[1fr_auto] gap-x-3 rounded-md px-2 py-1.5 text-left hover:bg-hover ${selected ? "bg-hover" : ""}`}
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

/** Spells out the route that the canvas shows. */
export function RouteBar({ route, onClose }: { route: Route; onClose: () => void }) {
  const { failure, paths, complete } = route;
  return (
    <div
      role="status"
      className="absolute top-3 left-1/2 z-10 flex w-max max-w-[calc(100%-24px)] -translate-x-1/2 items-start gap-2 rounded-lg border border-line-strong bg-raised py-2 pr-2 pl-3.5 shadow-lg"
    >
      <div className="flex min-w-0 flex-col gap-0.5 py-0.5">
        {failure ? (
          <Way steps={attempt(route)} tone="text-danger" />
        ) : !paths.length ? (
          <Way
            steps={[
              { name: route.from, by: "start" },
              { name: route.to, by: "unknown" },
            ]}
            tone="text-ok"
          />
        ) : (
          paths.map((path, i) => <Way key={i} steps={paidSteps(path)} tone="text-ok" />)
        )}
        {failure && <p className="text-danger select-text">{failure.reason}.</p>}
        <p className="text-muted tabular-nums">
          {sats(route.amount_msat / 1000)} sat
          {failure ? " not paid" : `, fee ${sats(route.fee_msat)} msat`}
          {paths.length > 1 && `, in ${paths.length} parts`}
          {!failure && !paths.length && `. ${route.from} does not report the way it went.`}
          {!failure &&
            !complete &&
            paths.length > 0 &&
            `. Waiting for the rest of the way to ${route.to}.`}
          {failure && !complete && paths.length > 0 && ". Not every node reports the way it went."}
        </p>
      </div>
      <IconButton icon={X} label="Hide route" className="-my-0.5" onClick={onClose} />
    </div>
  );
}
