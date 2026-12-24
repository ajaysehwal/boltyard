import { api } from "../api";
import type { HoldInvoice } from "../bindings/HoldInvoice";
import { useAction, useHoldInvoices } from "../store";
import { Button, Section, sats } from "../ui";

/** Hold invoices that still need a decision. Settled ones are among the payments. */
export function OpenHoldInvoices({ network, node }: { network: string; node: string }) {
  const { data = [], error } = useHoldInvoices(network, node);
  const open = data.filter((i) => i.status === "waiting" || i.status === "held");
  if (!open.length && !error) return null;
  return (
    <Section title="Hold invoices">
      {error && <p className="break-words text-danger select-text">{String(error)}</p>}
      <ul className="flex flex-col divide-y divide-line">
        {open.map((invoice) => (
          <OpenInvoice key={invoice.payment_hash} network={network} node={node} invoice={invoice} />
        ))}
      </ul>
    </Section>
  );
}

function OpenInvoice({
  network,
  node,
  invoice,
}: {
  network: string;
  node: string;
  invoice: HoldInvoice;
}) {
  const { payment_hash: hash, amount_msat, memo, can_settle } = invoice;
  const amount = `${sats(amount_msat / 1000)} sat`;
  const held = invoice.status === "held";
  const settle = useAction(api.settleInvoice, `${node} received ${amount}`);
  const cancel = useAction(
    api.cancelInvoice,
    held ? `${amount} went back to the sender` : "Invoice canceled",
  );
  const busy = settle.pending || cancel.pending;
  return (
    <li className="flex flex-col gap-2 py-3 first:pt-0 last:pb-0">
      <div className="flex items-baseline justify-between gap-3">
        <span className="font-semibold tabular-nums">{amount}</span>
        <span className={held ? "text-warn" : "text-muted"}>
          {held ? "Payment on hold" : "Not paid yet"}
        </span>
      </div>
      <p className="truncate text-muted" title={memo || hash}>
        {memo || <span className="font-mono text-[12px]">{hash}</span>}
      </p>
      {held && !can_settle && (
        <p className="text-muted">Only the software that created this invoice can settle it.</p>
      )}
      <div className="flex gap-2">
        {held && can_settle && (
          <Button
            variant="primary"
            busy={settle.pending}
            disabled={busy}
            onClick={() => settle.run([network, node, hash])}
          >
            Settle
          </Button>
        )}
        <Button
          busy={cancel.pending}
          disabled={busy}
          onClick={() => cancel.run([network, node, hash])}
        >
          Cancel
        </Button>
      </div>
    </li>
  );
}
