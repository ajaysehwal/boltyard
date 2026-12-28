import {
  ArrowDownToLine,
  ArrowUpRight,
  Cable,
  Check,
  Copy,
  type LucideIcon,
  QrCode,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { api } from "../api";
import type { Capabilities } from "../bindings/Capabilities";
import { usePreferences } from "../preferences";
import { useAction, useOffer, useOpenChannel, useStored, useToast } from "../store";
import { Amount, Button, Dialog, Field, Fold, Segmented, Select, sats } from "../ui";
import { QrToggle } from "./Qr";

interface FormProps {
  submit: string;
  busy: boolean;
  disabled?: boolean;
  onSubmit: () => void;
  children: ReactNode;
}

/** One operation: its inputs, then a full-width button that says what it does. */
export function ActionForm({ submit, busy, disabled, onSubmit, children }: FormProps) {
  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit();
      }}
    >
      {children}
      <Button type="submit" variant="primary" busy={busy} disabled={disabled}>
        {submit}
      </Button>
    </form>
  );
}

interface ActionProps {
  network: string;
  node: string;
  /** Other Lightning nodes of the network. */
  peers: string[];
  /** What the implementation of the node supports. */
  can?: Capabilities | null;
  /** Called with the payment hash of a paid invoice. */
  onPaid?: (hash: string) => void;
  /** Called when there is nothing left to do or to show. */
  onDone?: () => void;
}

/** What a Lightning node can do. The panel and the node menu show the same forms. */
export const actions = {
  "Create invoice": { icon: QrCode, Form: Receive },
  "Pay invoice": { icon: ArrowUpRight, Form: Pay },
  "Open channel": { icon: Cable, Form: OpenChannel },
  "Deposit on-chain": { icon: ArrowDownToLine, Form: Deposit },
} satisfies Record<string, { icon: LucideIcon; Form: (props: ActionProps) => ReactNode }>;

export type ActionName = keyof typeof actions;
export const actionNames = Object.keys(actions) as ActionName[];

export function Actions(props: ActionProps) {
  const [open, setOpen] = useStored<string | null>("action", "Create invoice");
  return actionNames.map((name) => {
    const { icon, Form } = actions[name];
    return (
      <Fold
        key={name}
        title={name}
        icon={icon}
        open={open === name}
        onToggle={() => setOpen(open === name ? null : name)}
      >
        <Form {...props} />
      </Fold>
    );
  });
}

export function ActionDialog({
  action,
  onClose,
  ...props
}: ActionProps & { action: ActionName; onClose: () => void }) {
  const { Form } = actions[action];
  return (
    <Dialog title={`${action} · ${props.node}`} onClose={onClose}>
      <div className="p-5">
        <Form {...props} onDone={onClose} />
      </div>
    </Dialog>
  );
}

/** Pays an invoice or an offer. The amount is for an offer that leaves it open. */
const payRequest = (network: string, node: string, request: string, amount: number | null) =>
  isOffer(request)
    ? api.payOffer(network, node, request, amount)
    : api.payInvoice(network, node, request);

const isOffer = (request: string) => /^lno1/i.test(request);

function Pay({ network, node, can, onPaid, onDone }: ActionProps) {
  const [{ invoiceSat }] = usePreferences();
  const [text, setText] = useState("");
  const [amount, setAmount] = useState(invoiceSat);
  const request = text.trim();
  const offered = isOffer(request);
  const refused = offered && !can?.pay_offers;
  const { data: offer, error } = useOffer(network, node, offered && !refused ? request : "");
  const open = !!offer && offer.amount_msat === null;
  const pay = useAction(payRequest, (p) =>
    p.held
      ? `${sats(p.amount_msat / 1000)} sat on hold until the receiver settles or cancels`
      : `Paid ${sats(p.amount_msat / 1000)} sat, fee ${sats(p.fee_msat)} msat`,
  );
  return (
    <ActionForm
      submit="Pay"
      busy={pay.pending}
      disabled={!request || (offered && !offer)}
      onSubmit={() =>
        pay.run(
          [network, node, request, open ? amount : null],
          (p) => (setText(""), p.held || onPaid?.(p.payment_hash), onDone?.()),
        )
      }
    >
      <Field
        label={can?.pay_offers ? "Invoice or offer" : "Invoice"}
        placeholder={can?.pay_offers ? "lnbcrt… or lno1…" : "lnbcrt…"}
        value={text}
        onChange={(e) => setText(e.target.value)}
      />
      {refused && (
        <p role="status" className="text-warn">
          This is a BOLT 12 offer, which {node} cannot pay. Core Lightning nodes can.
        </p>
      )}
      {offered && error && (
        <p role="status" className="break-words text-warn">
          {String(error)}
        </p>
      )}
      {offer && (
        <p role="status">
          <span className="font-semibold tabular-nums">
            {offer.amount_msat === null
              ? "Offer for any amount"
              : `Offer for ${sats(offer.amount_msat / 1000)} sat`}
          </span>
          {offer.description && (
            <span className="block break-words text-muted">{offer.description}</span>
          )}
        </p>
      )}
      {open && <Amount label="Amount" value={amount} onChange={setAmount} />}
    </ActionForm>
  );
}

/** How long to show that something was copied before closing what it was copied from. */
const COPIED_MS = 800;

/** Copies an invoice or offer and says so. Has the focus, so Enter creates it and Enter again copies it. */
function CopyCreated({
  what,
  value,
  onDone,
}: {
  what: string;
  value: string;
  onDone?: () => void;
}) {
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => (setCopied(false), onDone?.()), COPIED_MS);
    return () => clearTimeout(timer);
    // Renders of the parent must not restart the timer.
  }, [copied]);
  const copy = () =>
    navigator.clipboard.writeText(value).then(
      () => setCopied(true),
      (e) => toast(String(e), true),
    );
  return (
    <Button
      variant="primary"
      icon={copied ? Check : Copy}
      aria-live="polite"
      autoFocus
      onClick={copy}
    >
      {copied ? "Copied" : `Copy ${what}`}
    </Button>
  );
}

type InvoiceType = "standard" | "hold" | "offer";

const amounts = ["fixed", "any"] as const;

const create = async (
  network: string,
  node: string,
  type: InvoiceType,
  amount: number | null,
  memo: string,
) =>
  type === "offer"
    ? (await api.createOffer(network, node, amount, memo)).bolt12
    : (await api.createInvoice(network, node, amount!, memo, type === "hold")).bolt11;

function Receive({ network, node, can, onDone }: ActionProps) {
  const [{ invoiceSat }] = usePreferences();
  const [amount, setAmount] = useState(invoiceSat);
  const [memo, setMemo] = useState("");
  const types: InvoiceType[] = [
    "standard",
    ...(can?.hold_invoices ? ["hold" as const] : []),
    ...(can?.create_offers ? ["offer" as const] : []),
  ];
  const [picked, setPicked] = useState<InvoiceType>("standard");
  // The panel keeps this form while another node is selected, which may not have the type.
  const type = types.includes(picked) ? picked : "standard";
  const hold = type === "hold";
  const [amountType, setAmountType] = useState<(typeof amounts)[number]>("fixed");
  const open = type === "offer" && amountType === "any";
  const what = type === "offer" ? "offer" : "invoice";
  const [created, setCreated] = useState<string>();
  const creation = useAction(create);
  if (created) {
    return (
      <div className="flex flex-col gap-3">
        <p>
          <span className="font-semibold tabular-nums">
            {open ? "Any amount" : `${sats(amount)} sat`}
          </span>{" "}
          to {node}
          {hold && ", on hold"}
          {type === "offer" && ", as often as you like"}
          {memo && <span className="block break-words text-muted">{memo}</span>}
        </p>
        <p className="truncate rounded-md border border-line bg-canvas px-3 py-2 font-mono text-[12px] select-text">
          {created}
        </p>
        {/* Uppercase makes a coarser code that scans more easily. Both kinds ignore case. */}
        <QrToggle
          label={`QR code of an ${what} for ${open ? "any amount" : `${sats(amount)} sat`}`}
          value={created.toUpperCase()}
        >
          <CopyCreated what={what} value={created} onDone={onDone} />
        </QrToggle>
        <Button onClick={() => setCreated(undefined)}>New {what}</Button>
      </div>
    );
  }
  return (
    <ActionForm
      submit={`Create ${what}`}
      busy={creation.pending}
      onSubmit={() => creation.run([network, node, type, open ? null : amount, memo], setCreated)}
    >
      {types.length > 1 && (
        <div className="flex flex-col gap-1.5">
          <Segmented label="Invoice type" options={types} value={type} onChange={setPicked} />
          {hold && (
            <p className="text-muted">
              The payment stays on hold until you settle or cancel it in the Actions tab.
            </p>
          )}
          {type === "offer" && (
            <p className="text-muted">
              A BOLT 12 offer can be paid many times, by nodes that support offers.
            </p>
          )}
        </div>
      )}
      {type === "offer" && (
        <Segmented
          label="Amount of the offer"
          options={amounts}
          names={{ fixed: "Fixed amount", any: "Any amount" }}
          value={amountType}
          onChange={setAmountType}
        />
      )}
      {!open && <Amount label="Amount" value={amount} onChange={setAmount} />}
      <Field
        label="Memo (optional)"
        value={memo}
        maxLength={200}
        onChange={(e) => setMemo(e.target.value)}
      />
    </ActionForm>
  );
}

function OpenChannel({ network, node, peers, onDone }: ActionProps) {
  const [{ channelSat }] = usePreferences();
  const [picked, setPicked] = useState("");
  const [capacity, setCapacity] = useState(channelSat);
  // The picked node can be removed while this form is open.
  const peer = peers.includes(picked) ? picked : peers[0];
  const open = useOpenChannel();
  if (!peer) return <p className="text-muted">Add another Lightning node to open a channel.</p>;
  return (
    <ActionForm
      submit="Open channel"
      busy={open.pending}
      onSubmit={() => {
        open.run(network, node, peer, capacity);
        // The canvas shows the channel while it is being opened.
        onDone?.();
      }}
    >
      <Select label="To" value={peer} onChange={(e) => setPicked(e.target.value)}>
        {peers.map((p) => (
          <option key={p}>{p}</option>
        ))}
      </Select>
      <Amount label="Capacity" min={20_000} value={capacity} onChange={setCapacity} />
    </ActionForm>
  );
}

function Deposit({ network, node, onDone }: ActionProps) {
  const [{ depositSat }] = usePreferences();
  const [amount, setAmount] = useState(depositSat);
  const fund = useAction(api.fund, `${node} funded`);
  return (
    <ActionForm
      submit="Deposit"
      busy={fund.pending}
      onSubmit={() => fund.run([network, node, amount], onDone)}
    >
      <Amount label="Amount" min={1000} value={amount} onChange={setAmount} />
    </ActionForm>
  );
}
