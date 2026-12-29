import { useQuery } from "@tanstack/react-query";
import { ChevronRight, Plus, Users } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { HubAccount } from "../bindings/HubAccount";
import type { NodeState } from "../bindings/NodeState";
import { useAction } from "../store";
import { Amount, Button, CopyRow, Field, Section, sats } from "../ui";
import { ActionForm } from "./Actions";
import { PhoneAccess } from "./PhoneAccess";
import { QrToggle } from "./Qr";

/** Accounts on top of a node, for wallets. Its address is never that of the node itself. */
export function Lndhub({ network, node }: { network: string; node: NodeState }) {
  const { name } = node;
  const running = node.status === "running";
  const { data: hub, error } = useQuery({
    queryKey: ["lndhub", network, name, node.status, node.lndhub, node.lndhub_running],
    queryFn: () => api.lndhub(network, name),
    enabled: running && node.lndhub,
    refetchInterval: 5000,
  });
  const toggle = useAction(api.setLndhub);
  const tunnel = useAction(api.setLndhubTunnel);
  const create = useAction(api.addHubAccount);
  const [label, setLabel] = useState<string>();
  const [shown, setShown] = useState<string>();
  if (!running) {
    return (
      <Section title="LNDhub">
        <p className="text-muted">
          The hub will start with {name}. Turning it off keeps its accounts.
        </p>
        <Button busy={toggle.pending} onClick={() => toggle.run([network, name, false])}>
          Turn off hub
        </Button>
      </Section>
    );
  }
  const url = node.lndhub && (hub?.public_url ?? hub?.url);
  const failed = error ? String(error) : hub?.error;
  if (!url) {
    return (
      <Section title="LNDhub">
        <p className={node.lndhub && failed ? "break-words text-warn select-text" : "text-muted"}>
          {!node.lndhub
            ? `Gives wallets such as ZEUS and BlueWallet accounts on ${name}. They share its channels, and are saved with the node. Downloads about 18 MB the first time.`
            : failed
              ? `${name}: ${failed}`
              : "Checking the hub…"}
        </p>
        <Button
          icon={Users}
          busy={toggle.pending}
          onClick={() => toggle.run([network, name, true])}
        >
          {node.lndhub ? "Retry hub" : "Enable LNDhub"}
        </Button>
        {node.lndhub && (
          <Button disabled={toggle.pending} onClick={() => toggle.run([network, name, false])}>
            Turn off hub
          </Button>
        )}
      </Section>
    );
  }
  const accounts = hub?.accounts ?? [];
  const isPublic = !!hub?.public_url;
  return (
    <Section
      title="LNDhub"
      action={
        <span className={isPublic ? "text-warn" : "text-ok"}>{isPublic ? "Public" : "Local"}</span>
      }
    >
      {accounts.length === 0 ? (
        <p className="text-muted">
          Create an account, then import its link in a wallet such as ZEUS or BlueWallet.
        </p>
      ) : (
        <ul className="divide-y divide-line rounded-md border border-line">
          {accounts.map((account) => (
            <li key={account.login}>
              <Account
                network={network}
                node={name}
                account={account}
                open={shown === account.login}
                onToggle={() => setShown(shown === account.login ? undefined : account.login)}
              />
            </li>
          ))}
        </ul>
      )}
      {label === undefined ? (
        <Button icon={Plus} onClick={() => setLabel("")}>
          New account
        </Button>
      ) : (
        <ActionForm
          submit="Create account"
          busy={create.pending}
          onSubmit={() =>
            create.run([network, name, label.trim()], (login) => {
              setLabel(undefined);
              setShown(login);
            })
          }
        >
          <Field
            label="Account name"
            autoFocus
            required
            maxLength={40}
            value={label}
            onChange={(e) => setLabel(e.target.value)}
          />
          <Button disabled={create.pending} onClick={() => setLabel(undefined)}>
            Cancel
          </Button>
        </ActionForm>
      )}
      <PhoneAccess
        key={String(isPublic)}
        what="hub"
        risk="Anyone with the address can create accounts, and anyone with a link can spend its test sats."
        open={isPublic}
        busy={tunnel.pending}
        disabled={toggle.pending}
        onChange={(on) => tunnel.run([network, name, on])}
      />
      <Button
        busy={toggle.pending}
        disabled={tunnel.pending}
        onClick={() => toggle.run([network, name, false])}
      >
        Turn off hub
      </Button>
    </Section>
  );
}

interface AccountProps {
  network: string;
  node: string;
  account: HubAccount;
  open: boolean;
  onToggle: () => void;
}

function Account({ network, node, account, open, onToggle }: AccountProps) {
  const [amount, setAmount] = useState(10_000);
  const fund = useAction(api.fundHubAccount, `Added ${sats(amount)} sat`);
  const title = account.label || "From a wallet";
  const link = account.public_link ?? account.link;
  return (
    <>
      <button
        type="button"
        aria-expanded={open}
        title={account.login}
        onClick={onToggle}
        className="flex h-10 w-full items-center gap-2 rounded-md px-3 text-left hover:bg-canvas"
      >
        <ChevronRight
          size={14}
          aria-hidden
          className={`shrink-0 text-muted transition-transform ${open ? "rotate-90" : ""}`}
        />
        <span className="min-w-0 flex-1 truncate">{title}</span>
        <span className="shrink-0 tabular-nums">{sats(account.balance_sat)} sat</span>
      </button>
      {open && (
        <div className="flex flex-col gap-3 px-3 pt-1 pb-3">
          <CopyRow label="Account link" value={link} />
          <p className="text-muted">
            {account.public_link
              ? "Import this link in the wallet. Whoever has it can spend the balance."
              : "Works for wallets on this computer. For a phone, choose Use from a phone first."}
          </p>
          <QrToggle label={`QR code to import ${title} in a wallet`} value={link} />
          <ActionForm
            submit="Add funds"
            busy={fund.pending}
            onSubmit={() => fund.run([network, node, account.login, amount])}
          >
            <Amount label="Test sats, without a payment" value={amount} onChange={setAmount} />
          </ActionForm>
        </div>
      )}
    </>
  );
}
