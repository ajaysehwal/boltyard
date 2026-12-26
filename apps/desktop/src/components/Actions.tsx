import {
  ArrowDownToLine,
  ArrowUpRight,
  Cable,
  Check,
  Copy,
  ExternalLink,
  type LucideIcon,
  QrCode,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { api } from "../api";
import { usePreferences } from "../preferences";
import { useAction, useOpenChannel, usePublicChain, useStored, useToast } from "../store";
import { Amount, Button, CopyRow, Dialog, Field, Fold, Segmented, Select, sats } from "../ui";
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
  /** Whether the node can create hold invoices. */
  holds: boolean;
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

function Pay({ network, node, onPaid, onDone }: ActionProps) {
  const [bolt11, setBolt11] = useState("");
  const isPublic = usePublicChain();
  const pay = useAction(api.payInvoice, (p) =>
    p.held
      ? `${sats(p.amount_msat / 1000)} sat on hold until the receiver settles or cancels`
      : `Paid ${sats(p.amount_msat / 1000)} sat, fee ${sats(p.fee_msat)} msat`,
  );
  return (
    <ActionForm
      submit="Pay"
      busy={pay.pending}
      disabled={!bolt11.trim()}
      onSubmit={() =>
        pay.run(
          [network, node, bolt11.trim()],
          (p) => (setBolt11(""), p.held || onPaid?.(p.payment_hash), onDone?.()),
        )
      }
    >
      <Field
        label="Invoice"
        placeholder={isPublic ? "lntbs…" : "lnbcrt…"}
        value={bolt11}
        onChange={(e) => setBolt11(e.target.value)}
      />
    </ActionForm>
  );
}

/** How long to show that something was copied before closing what it was copied from. */
const COPIED_MS = 800;

/** Copies the invoice and says so. Has the focus, so Enter creates an invoice and Enter again copies it. */
function CopyInvoice({ bolt11, onDone }: { bolt11: string; onDone?: () => void }) {
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => (setCopied(false), onDone?.()), COPIED_MS);
    return () => clearTimeout(timer);
    // Renders of the parent must not restart the timer.
  }, [copied]);
  const copy = () =>
    navigator.clipboard.writeText(bolt11).then(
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
      {copied ? "Copied" : "Copy invoice"}
    </Button>
  );
}

const invoiceTypes = ["standard", "hold"] as const;

function Receive({ network, node, holds, onDone }: ActionProps) {
  const [{ invoiceSat }] = usePreferences();
  const [amount, setAmount] = useState(invoiceSat);
  const [memo, setMemo] = useState("");
  const [type, setType] = useState<(typeof invoiceTypes)[number]>("standard");
  const hold = holds && type === "hold";
  const [created, setCreated] = useState<string>();
  const invoice = useAction(api.createInvoice);
  if (created) {
    return (
      <div className="flex flex-col gap-3">
        <p>
          <span className="font-semibold tabular-nums">{sats(amount)} sat</span> to {node}
          {hold && ", on hold"}
          {memo && <span className="block break-words text-muted">{memo}</span>}
        </p>
        <p className="truncate rounded-md border border-line bg-canvas px-3 py-2 font-mono text-[12px] select-text">
          {created}
        </p>
        {/* Uppercase makes a coarser code that scans more easily. Invoices ignore case. */}
        <QrToggle
          label={`QR code of an invoice for ${sats(amount)} sat`}
          value={created.toUpperCase()}
        >
          <CopyInvoice bolt11={created} onDone={onDone} />
        </QrToggle>
        <Button onClick={() => setCreated(undefined)}>New invoice</Button>
      </div>
    );
  }
  return (
    <ActionForm
      submit="Create invoice"
      busy={invoice.pending}
      onSubmit={() => invoice.run([network, node, amount, memo, hold], (i) => setCreated(i.bolt11))}
    >
      {holds && (
        <div className="flex flex-col gap-1.5">
          <Segmented label="Invoice type" options={invoiceTypes} value={type} onChange={setType} />
          {hold && (
            <p className="text-muted">
              The payment stays on hold until you settle or cancel it in the Actions tab.
            </p>
          )}
        </div>
      )}
      <Amount label="Amount" value={amount} onChange={setAmount} />
      <Field
        label="Memo (optional)"
        value={memo}
        maxLength={200}
        onChange={(e) => setMemo(e.target.value)}
      />
    </ActionForm>
  );
}

/** Stands for a node that is not in this network. Not a valid name, so no node can have it. */
const ELSEWHERE = "@";

function OpenChannel({ network, node, peers, onDone }: ActionProps) {
  const isPublic = usePublicChain();
  const [address, setAddress] = useState("");
  const [{ channelSat }] = usePreferences();
  const [picked, setPicked] = useState("");
  const [capacity, setCapacity] = useState(channelSat);
  // The picked node can be removed while this form is open.
  const peer = peers.includes(picked) || (isPublic && picked) ? picked : peers[0];
  const elsewhere = isPublic && (!peer || peer === ELSEWHERE);
  const open = useOpenChannel();
  if (!peer && !isPublic)
    return <p className="text-muted">Add another Lightning node to open a channel.</p>;
  return (
    <ActionForm
      submit="Open channel"
      busy={open.pending}
      onSubmit={() => {
        open.run(network, node, elsewhere ? address.trim() : peer!, capacity);
        // The canvas shows the channel while it is being opened.
        onDone?.();
      }}
    >
      <Select
        label="To"
        value={elsewhere ? ELSEWHERE : peer}
        onChange={(e) => setPicked(e.target.value)}
      >
        {peers.map((p) => (
          <option key={p}>{p}</option>
        ))}
        {isPublic && <option value={ELSEWHERE}>A node outside this network</option>}
      </Select>
      {elsewhere && (
        <Field
          label="Address of the node"
          required
          pattern="\s*0[23][0-9a-fA-F]{64}@\S+\s*"
          title="A public key and a host, such as 02ab…@host:9735"
          placeholder="02ab…@host:9735"
          value={address}
          onChange={(e) => setAddress(e.target.value)}
        />
      )}
      <Amount label="Capacity" min={20_000} value={capacity} onChange={setCapacity} />
    </ActionForm>
  );
}

/** On a public chain, coins come from outside. */
function DepositAddress({ network, node }: ActionProps) {
  const [address, setAddress] = useState<string>();
  const create = useAction(api.newAddress);
  const faucet = useAction(api.openFaucet);
  return (
    <div className="flex flex-col gap-3">
      <p className="text-muted">
        Send Mutinynet coins to an address of {node}, for instance from the faucet. They show up in
        about two minutes.
      </p>
      {address && (
        <>
          <CopyRow label="Address" value={address} />
          <QrToggle label={`QR code of an address of ${node}`} value={`bitcoin:${address}`} />
        </>
      )}
      <Button
        variant={address ? "secondary" : "primary"}
        busy={create.pending}
        onClick={() => create.run([network, node], setAddress)}
      >
        {address ? "New address" : "Show address"}
      </Button>
      <Button icon={ExternalLink} onClick={() => faucet.run([])}>
        Open faucet
      </Button>
    </div>
  );
}

function Deposit(props: ActionProps) {
  return usePublicChain() ? <DepositAddress {...props} /> : <DepositForm {...props} />;
}

function DepositForm({ network, node, onDone }: ActionProps) {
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
