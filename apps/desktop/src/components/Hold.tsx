import { Copy, X } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { HoldInvoice } from "../bindings/HoldInvoice";
import { useAction, useCopy, useHoldInvoices } from "../store";
import { Button, IconButton, Section, sats } from "../ui";

/** Hold invoices that still need a decision. Settled ones are among the payments. */
export function OpenHoldInvoices({ network, node }: { network: string; node: string }) {
  const { data = [], error } = useHoldInvoices(network, node);
  const open = data.filter((i) => i.status === "waiting" || i.status === "held");
  if (!open.length && !error) return null;
  return (
    <Section title="Hold invoices">
      {error && <p className="break-words text-danger select-text">{String(error)}</p>}
      {!!open.length && (
        <table className="-mt-1 w-full table-fixed text-left">
          <thead className="border-b border-line text-muted">
            <tr className="*:h-8 *:font-medium">
              <th>Amount (sat)</th>
              <th className="w-20">Status</th>
              <th className="w-26">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {open.map((invoice) => (
              <OpenInvoice
                key={invoice.payment_hash}
                network={network}
                node={node}
                invoice={invoice}
              />
            ))}
          </tbody>
        </table>
      )}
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
  const { payment_hash: hash, bolt11, amount_msat, memo, can_settle } = invoice;
  const amount = sats(amount_msat / 1000);
  const held = invoice.status === "held";
  const copy = useCopy();
  const settle = useAction(api.settleInvoice, `${node} received ${amount} sat`);
  const cancel = useAction(
    api.cancelInvoice,
    held ? `${amount} sat went back to the sender` : "Invoice canceled",
  );
  // Cancelling cannot be undone, so it takes a second click in the same place.
  const [sure, setSure] = useState(false);
  return (
    <tr className="h-11 *:py-1.5">
      <td className="pr-2">
        <p title={`${amount} sat`} className="truncate font-semibold tabular-nums">
          {amount}
        </p>
        {memo && (
          <p title={memo} className="truncate text-[12px] text-muted">
            {memo}
          </p>
        )}
        {held && !can_settle && (
          <p
            title="Only the software that created this invoice can settle it"
            className="truncate text-[12px] text-muted"
          >
            Made elsewhere
          </p>
        )}
      </td>
      <td>
        <span
          title={
            held ? "The payment waits until you settle or cancel it" : "Nobody has paid it yet"
          }
          className="flex items-center gap-1.5"
        >
          <span
            aria-hidden
            className={`size-2 shrink-0 rounded-full ${held ? "bg-warn" : "bg-muted/50"}`}
          />
          {held ? "On hold" : "Unpaid"}
        </span>
      </td>
      <td>
        <div className="flex justify-end gap-1">
          {sure || cancel.pending ? (
            <Button
              autoFocus
              variant="danger"
              busy={cancel.pending}
              onBlur={() => setSure(false)}
              onClick={() => cancel.run([network, node, hash])}
            >
              Cancel
            </Button>
          ) : (
            <>
              {held && can_settle && (
                <Button
                  variant="primary"
                  busy={settle.pending}
                  onClick={() => settle.run([network, node, hash])}
                >
                  Settle
                </Button>
              )}
              {!held && (
                <IconButton
                  icon={Copy}
                  label={`Copy the invoice for ${amount} sat`}
                  onClick={() => copy("Invoice", bolt11)}
                />
              )}
              <IconButton
                icon={X}
                label={held ? `Send ${amount} sat back` : `Cancel the invoice for ${amount} sat`}
                disabled={settle.pending}
                onClick={() => setSure(true)}
              />
            </>
          )}
        </div>
      </td>
    </tr>
  );
}
