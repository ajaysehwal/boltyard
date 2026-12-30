import { Globe, LoaderCircle } from "lucide-react";
import { useEffect, useRef } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import { useAction, useTor, useTunnel } from "../store";
import { Button, CopyRow, Section } from "../ui";
import { Cashu } from "./Cashu";
import { LightningNodeConnect } from "./Lnc";
import { Lndhub } from "./Lndhub";
import { QrToggle } from "./Qr";
import { TorIcon } from "./TorIcon";

interface NodeProps {
  network: string;
  node: NodeState;
}

const canMint = ({ kind }: NodeState) => kind === "lnd" || kind === "cln";
const canHub = ({ kind }: NodeState) => kind === "lnd";

/** Whether there is anything that can be turned on for this node. */
export const hasServices = (node: NodeState) =>
  !!node.capabilities?.remote_port || !!node.capabilities?.lnc || canMint(node) || canHub(node);

/** What can be turned on for a node: ways to reach it from elsewhere, and servers next to it. */
export function Services({ network, node }: NodeProps) {
  const running = node.status === "running";
  const remote = !!node.capabilities?.remote_port;
  const tunnel = useRef<HTMLDivElement>(null);
  const hadTunnel = useRef(node.tunnel);
  // It can be opened from elsewhere, such as the menu of the node, and is below the fold.
  useEffect(() => {
    if (node.tunnel && !hadTunnel.current)
      tunnel.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    hadTunnel.current = node.tunnel;
  }, [node.tunnel]);
  // The servers can be turned off while their node is stopped. The rest needs it to run.
  if (!running)
    return node.status === "stopped" ? (
      <>
        {node.cashu && <Cashu network={network} node={node} />}
        {node.lndhub && <Lndhub network={network} node={node} />}
      </>
    ) : null;
  return (
    <>
      {canMint(node) && <Cashu network={network} node={node} />}
      {canHub(node) && <Lndhub network={network} node={node} />}
      {remote && <TorAccess network={network} node={node} />}
      {node.capabilities?.lnc && <LightningNodeConnect network={network} node={node} />}
      {remote && (
        <div ref={tunnel}>
          <RemoteAccess network={network} node={node} />
        </div>
      )}
    </>
  );
}

/** An onion address for the node, for wallets and for other nodes. */
function TorAccess({ network, node }: NodeProps) {
  const turnOn = useAction(
    (n: string) => api.setTor(network, n, true),
    `${node.name} uses Tor now`,
  );
  const turnOff = useAction(
    (n: string) => api.setTor(network, n, false),
    `${node.name} no longer uses Tor`,
  );
  const tor = useTor(network, node.name, node.tor).data;
  if (!node.tor) {
    return (
      <Section title="Tor">
        <p className="text-muted">
          Gives this node a permanent onion address, and lets it reach other nodes over Tor.
          Restarts the node.
        </p>
        <Button icon={TorIcon} busy={turnOn.pending} onClick={() => turnOn.run([node.name])}>
          {turnOn.pending ? "Restarting with Tor…" : "Turn on Tor"}
        </Button>
      </Section>
    );
  }
  return (
    <Section title="Tor">
      {tor ? (
        <>
          <p className="text-muted">
            Works in wallets that support Tor, such as Zeus. Anyone who has the wallet link controls
            this node.
          </p>
          <QrToggle
            label={`QR code to connect a wallet to ${node.name} over Tor`}
            value={tor.link}
          />
          <CopyRow label="Wallet link" value={tor.link} />
          <CopyRow label="REST URL" value={tor.url} />
          {tor.peer && <CopyRow label="Peer address" value={tor.peer} />}
          <CopyRow label="SOCKS proxy on this computer" value={tor.socks} />
        </>
      ) : (
        <div
          role="status"
          className="flex items-center gap-3 rounded-lg border border-line px-3 py-2.5"
        >
          <LoaderCircle size={16} aria-hidden className="shrink-0 animate-spin text-accent" />
          <div>
            <p>Publishing the onion address…</p>
            <p className="text-muted">Usually takes less than a minute.</p>
          </div>
        </div>
      )}
      <Button
        variant="off"
        busy={turnOff.pending}
        disabled={turnOn.pending}
        onClick={() => turnOff.run([node.name])}
      >
        Turn off and restart node
      </Button>
    </Section>
  );
}

/** A public address for the node, so a phone can use it from any network. */
function RemoteAccess({ network, node }: NodeProps) {
  const open = useAction(api.openTunnel, `${node.name} can be reached from anywhere`);
  const close = useAction(api.closeTunnel, `The tunnel to ${node.name} is closed`);
  const tunnel = useTunnel(network, node.name, node.tunnel).data;
  if (node.tunnel && tunnel) {
    return (
      <Section title="Use from a phone">
        <p className="text-muted">
          Scan or paste the link in a wallet that supports it, such as Zeus. Anyone who has it
          controls this node.
        </p>
        <QrToggle label={`QR code to connect a wallet to ${node.name}`} value={tunnel.link} />
        <CopyRow label="Wallet link" value={tunnel.link} />
        <CopyRow label="REST URL" value={tunnel.url} />
        <CopyRow label={tunnel.secret.label} value={tunnel.secret.value} />
        <Button busy={close.pending} onClick={() => close.run([network, node.name])}>
          Close tunnel
        </Button>
      </Section>
    );
  }
  const opening = open.pending || node.tunnel;
  return (
    <Section title="Use from a phone">
      <p className="text-muted">
        Gives this node a temporary public address through Cloudflare, under its website terms. No
        account needed. Cloudflare can read the traffic, so use it for testing only.
      </p>
      <Button icon={Globe} busy={opening} onClick={() => open.run([network, node.name])}>
        {opening ? "Opening, about 30 seconds…" : "Open tunnel"}
      </Button>
    </Section>
  );
}
