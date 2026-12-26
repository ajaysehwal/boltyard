import { ArrowLeftRight } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import type { Ends, Link } from "../graph";
import { usePreferences } from "../preferences";
import { useAction, useCloseChannel, useOpenChannel, usePublicChain } from "../store";
import { Amount, Button, FormDialog, Segmented, sats } from "../ui";

/** Who pays and who receives, with a button that swaps them. */
function Direction({ from, to, onSwap }: { from: string; to: string; onSwap: () => void }) {
  const side = "min-w-0 flex-1 truncate rounded-md border border-line bg-canvas px-3 py-1.5";
  return (
    <div className="flex items-center gap-2 font-medium">
      <span className={side}>{from}</span>
      <Button icon={ArrowLeftRight} aria-label="Swap" title="Swap" onClick={onSwap} />
      <span className={`${side} text-right`}>{to}</span>
    </div>
  );
}

interface OpenProps {
  network: string;
  from: string;
  to: string;
  /** The sides of the cards it was dragged between. */
  ends?: Ends;
  nodes: NodeState[];
  onClose: () => void;
}

/** Closes right away. The canvas shows the channel while it is being opened. */
export function OpenChannelDialog({ network, nodes, onClose, ...picked }: OpenProps) {
  const [{ channelSat }] = usePreferences();
  const [capacity, setCapacity] = useState(channelSat);
  const [[from, to], setEnds] = useState([picked.from, picked.to] as const);
  const open = useOpenChannel();
  const funds = nodes.find((n) => n.name === from)?.balance.onchain_spendable_sat ?? 0;
  return (
    <FormDialog
      title="Open channel"
      submit="Open channel"
      busy={false}
      onClose={onClose}
      onSubmit={() => {
        const { ends } = picked;
        const swapped = ends && from !== picked.from ? { from: ends.to, to: ends.from } : ends;
        open.run(network, from, to, capacity, swapped);
        onClose();
      }}
    >
      <Direction from={from} to={to} onSwap={() => setEnds([to, from])} />
      <Amount label="Capacity" min={20_000} value={capacity} onChange={setCapacity} />
      <p className={capacity > funds ? "text-warn" : "text-muted"}>
        {from} pays for the channel, and has {sats(funds)} sat on-chain to spend.
      </p>
    </FormDialog>
  );
}

interface LinkProps {
  network: string;
  link: Link;
  onClose: () => void;
}

/** Moves money between the two nodes of a channel, without handling an invoice. */
export function PayPeerDialog({
  network,
  link,
  onPaid,
  onClose,
}: LinkProps & { onPaid: (hash: string) => void }) {
  const [{ invoiceSat }] = usePreferences();
  const [amount, setAmount] = useState(invoiceSat);
  const { local_msat, remote_msat } = link.channel;
  // Starts from the node that has more to send.
  const [forward, setForward] = useState(local_msat >= remote_msat);
  const [from, to] = forward ? [link.from, link.to] : [link.to, link.from];
  const pay = useAction(
    async () => {
      const { bolt11 } = await api.createInvoice(network, to, amount, "", false);
      return api.payInvoice(network, from, bolt11);
    },
    (p) => `${from} paid ${to} ${sats(p.amount_msat / 1000)} sat`,
  );
  const balance = (forward ? local_msat : remote_msat) / 1000;
  return (
    <FormDialog
      title="Send a payment"
      submit={`Pay ${to}`}
      busy={pay.pending}
      onClose={onClose}
      onSubmit={() => pay.run([], (p) => (onPaid(p.payment_hash), onClose()))}
    >
      <Direction from={from} to={to} onSwap={() => setForward(!forward)} />
      <Amount label="Amount" value={amount} onChange={setAmount} />
      <p className={amount > balance ? "text-warn" : "text-muted"}>
        {from} has {sats(balance)} sat in this channel, and has to keep a small reserve. The payment
        can take another way if {from} finds a better one.
      </p>
    </FormDialog>
  );
}

const ways = ["together", "force"] as const;

export function CloseChannelDialog({ network, link, onClose }: LinkProps) {
  const { from, to, channel } = link;
  const active = channel.state === "active";
  const [way, setWay] = useState<(typeof ways)[number]>(active ? "together" : "force");
  const close = useCloseChannel();
  const outpoint = channel.funding_outpoint;
  const isPublic = usePublicChain();
  return (
    <FormDialog
      title={`Close channel ${from} → ${to}?`}
      submit={way === "force" ? "Force close" : "Close channel"}
      danger
      busy={false}
      onClose={onClose}
      onSubmit={() => {
        if (outpoint) close.run([network, from, to, outpoint, way === "force"]);
        onClose();
      }}
    >
      {active && (
        <Segmented
          label="How to close"
          options={ways}
          names={{ together: "Together", force: "Force close" }}
          value={way}
          onChange={setWay}
        />
      )}
      <p className="text-muted">
        {way === "together"
          ? "Both nodes agree, and get their money on-chain."
          : `${from} publishes the latest state without asking ${to}. Its own money stays locked until ${isPublic ? "the chain is far enough, which can take hours" : "enough blocks are mined"}.`}
      </p>
    </FormDialog>
  );
}
