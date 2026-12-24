import { ArrowRight, X } from "lucide-react";
import type { Route } from "../bindings/Route";
import { stops } from "../graph";
import { IconButton, sats } from "../ui";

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
  shown?: Route;
  onShow: (route?: Route) => void;
}

/** Payments to pick from. The canvas shows the way the picked one went. */
export function PaymentList({ payments, node, shown, onShow }: ListProps) {
  if (!payments) return <p className="text-muted">Loading…</p>;
  if (!payments.length) return <p className="text-muted">No payments yet.</p>;
  return (
    <ul className="-mx-2 flex flex-col gap-0.5">
      {payments.map((p) => {
        const selected = p.payment_hash === shown?.payment_hash;
        return (
          <li key={p.payment_hash}>
            <button
              type="button"
              aria-pressed={selected}
              onClick={() => onShow(selected ? undefined : p)}
              className={`grid w-full grid-cols-[1fr_auto] gap-x-3 rounded-md px-2 py-1.5 text-left hover:bg-hover ${selected ? "bg-hover" : ""}`}
            >
              <span className="truncate">
                {p.from} → {p.to}
              </span>
              <span className="text-right tabular-nums">{sats(p.amount_msat / 1000)} sat</span>
              <span className="truncate text-muted">
                {[node && role(p, node), via(p)].filter(Boolean).join(", ")}
              </span>
              <span className="text-right text-muted">{time.format(p.created_at * 1000)}</span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** Spells out the route that the canvas shows. */
export function RouteBar({ route, onClose }: { route: Route; onClose: () => void }) {
  return (
    <div
      role="status"
      className="absolute top-3 left-1/2 z-10 flex max-w-[calc(100%-24px)] -translate-x-1/2 items-start gap-2 rounded-lg border border-line-strong bg-raised py-2 pr-2 pl-3.5 shadow-lg"
    >
      <div className="flex min-w-0 flex-col gap-0.5 py-0.5">
        {route.paths.map((path, i) => (
          <p key={i} className="flex flex-wrap items-center gap-x-1.5 font-semibold">
            {stops(path).map((name, at) => (
              <span key={at} className="flex min-w-0 items-center gap-1.5">
                {at > 0 && <ArrowRight size={13} aria-label="to" className="shrink-0 text-ok" />}
                <span className="max-w-40 truncate">{name}</span>
              </span>
            ))}
          </p>
        ))}
        <p className="text-muted tabular-nums">
          {sats(route.amount_msat / 1000)} sat, fee {sats(route.fee_msat)} msat
          {route.paths.length > 1 && `, in ${route.paths.length} parts`}
          {!route.complete && `. Waiting for the rest of the way to ${route.to}.`}
        </p>
      </div>
      <IconButton icon={X} label="Hide route" className="-my-0.5" onClick={onClose} />
    </div>
  );
}
