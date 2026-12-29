import { useQuery } from "@tanstack/react-query";
import { Plus, Users } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import { useAction } from "../store";
import { Button, Row, Section, sats } from "../ui";
import { HubAccountsDialog, type HubView } from "./HubAccounts";
import { PhoneAccess } from "./PhoneAccess";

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
  const [view, setView] = useState<HubView>();
  if (!running) {
    return (
      <Section title="LNDhub">
        <p className="text-muted">
          The hub will start with {name}. Turning it off keeps its accounts.
        </p>
        <Button
          variant="off"
          busy={toggle.pending}
          onClick={() => toggle.run([network, name, false])}
        >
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
          <Button
            variant="off"
            disabled={toggle.pending}
            onClick={() => toggle.run([network, name, false])}
          >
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
      <div>
        <Row label="Accounts">{accounts.length}</Row>
        <Row label="Total balance">
          {sats(accounts.reduce((sum, a) => sum + a.balance_sat, 0))} sat
        </Row>
      </div>
      <div className="grid grid-cols-2 gap-2">
        <Button icon={Users} onClick={() => setView("list")}>
          Accounts
        </Button>
        <Button icon={Plus} onClick={() => setView("new")}>
          New account
        </Button>
      </div>
      {view && (
        <HubAccountsDialog
          network={network}
          node={name}
          accounts={accounts}
          initial={view}
          onClose={() => setView(undefined)}
        />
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
        variant="off"
        busy={toggle.pending}
        disabled={tunnel.pending}
        onClick={() => toggle.run([network, name, false])}
      >
        Turn off hub
      </Button>
    </Section>
  );
}
