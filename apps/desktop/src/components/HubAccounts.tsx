import { ArrowLeft, ChevronRight, Plus } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { HubAccount } from "../bindings/HubAccount";
import { useAction } from "../store";
import { Amount, Button, CopyRow, Dialog, DialogForm, Empty, Field, IconButton, sats } from "../ui";
import { ActionForm } from "./Actions";
import { QrToggle } from "./Qr";

export type HubView = "list" | "new" | { login: string };

interface HubProps {
  network: string;
  node: string;
}

interface DialogProps extends HubProps {
  accounts: HubAccount[];
  initial: HubView;
  onClose: () => void;
}

/** Wallets can create accounts too, and those have no name. */
const nameOf = (account: HubAccount) => account.label || "From a wallet";

/** Everything about the accounts of a hub: the list, a new one, and the link of one. */
export function HubAccountsDialog({ network, node, accounts, initial, onClose }: DialogProps) {
  const [view, setView] = useState<HubView>(initial);
  const shown = typeof view === "object" ? accounts.find((a) => a.login === view.login) : undefined;
  const back = () => setView("list");
  return (
    <Dialog
      title={
        view === "new"
          ? `New account on ${node}`
          : shown
            ? `${nameOf(shown)} on ${node}`
            : `Accounts of ${node}`
      }
      size="medium"
      leading={
        view !== "list" && <IconButton icon={ArrowLeft} label="All accounts" onClick={back} />
      }
      onClose={onClose}
    >
      {view === "new" ? (
        <NewAccount
          network={network}
          node={node}
          onCancel={back}
          onCreated={(login) => setView({ login })}
        />
      ) : shown ? (
        <Account key={shown.login} network={network} node={node} account={shown} />
      ) : (
        <>
          <div className="flex items-center justify-between px-5 pt-4 pb-3">
            <span className="text-muted">
              {accounts.length} {accounts.length === 1 ? "account" : "accounts"}
            </span>
            <Button variant="primary" icon={Plus} onClick={() => setView("new")}>
              New account
            </Button>
          </div>
          <div className="h-100 overflow-y-auto border-t border-line">
            {accounts.length ? (
              <ul className="divide-y divide-line">
                {accounts.map((account) => (
                  <li key={account.login}>
                    <button
                      type="button"
                      onClick={() => setView({ login: account.login })}
                      className="flex h-13 w-full items-center gap-3 px-5 text-left hover:bg-hover/50"
                    >
                      <span className="min-w-0 flex-1">
                        <span className="block truncate font-medium">{nameOf(account)}</span>
                        <span className="block truncate font-mono text-[11.5px] text-muted">
                          {account.login}
                        </span>
                      </span>
                      <span className="shrink-0 tabular-nums">{sats(account.balance_sat)} sat</span>
                      <ChevronRight size={15} aria-hidden className="shrink-0 text-muted" />
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <Empty>No accounts yet. Create one, then import its link in a wallet.</Empty>
            )}
          </div>
        </>
      )}
    </Dialog>
  );
}

function NewAccount({
  network,
  node,
  onCancel,
  onCreated,
}: HubProps & { onCancel: () => void; onCreated: (login: string) => void }) {
  const [label, setLabel] = useState("");
  const [amount, setAmount] = useState(10_000);
  const create = useAction(api.addHubAccount);
  const fund = useAction(api.fundHubAccount);
  return (
    <DialogForm
      submit="Create account"
      busy={create.pending}
      onCancel={onCancel}
      onSubmit={() =>
        create.run([network, node, label.trim()], (login) => {
          if (amount) fund.run([network, node, login, amount]);
          onCreated(login);
        })
      }
    >
      <Field
        label="Name"
        value={label}
        required
        maxLength={40}
        pattern=".*\S.*"
        title="A name to recognize the account"
        placeholder="Coffee shop"
        onChange={(e) => setLabel(e.target.value)}
      />
      <Amount label="Test sats to start with" value={amount} min={0} onChange={setAmount} />
    </DialogForm>
  );
}

function Account({ network, node, account }: HubProps & { account: HubAccount }) {
  const [amount, setAmount] = useState(10_000);
  const fund = useAction(api.fundHubAccount, `Added ${sats(amount)} sat`);
  const { public_link } = account;
  return (
    <div className="flex flex-col gap-4 p-5">
      <div>
        <p className="text-muted">Balance</p>
        <p className="text-[20px] font-semibold tabular-nums select-text">
          {sats(account.balance_sat)} sat
        </p>
      </div>
      <CopyRow label="Account link" value={public_link ?? account.link} />
      {public_link ? (
        <>
          <p className="-mt-1 text-muted">
            Import this link in the wallet. Whoever has it can spend the balance.
          </p>
          <QrToggle
            label={`QR code to import ${nameOf(account)} in a wallet`}
            value={public_link}
          />
        </>
      ) : (
        <p className="-mt-1 text-muted">
          Works for wallets on this computer. For a phone, choose Use from a phone in the Services
          tab, and a QR code shows up here.
        </p>
      )}
      <div className="border-t border-line pt-4">
        <ActionForm
          submit="Add funds"
          busy={fund.pending}
          onSubmit={() => fund.run([network, node, account.login, amount])}
        >
          <Amount label="Test sats, without a payment" value={amount} onChange={setAmount} />
        </ActionForm>
      </div>
    </div>
  );
}
