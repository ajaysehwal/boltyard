import {
  ArrowUpRight,
  ExternalLink,
  Globe,
  LoaderCircle,
  ScrollText,
  SquareTerminal,
  Unplug,
  X,
} from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import type { Route } from "../bindings/Route";
import type { WebInterface } from "../bindings/WebInterface";
import { flow, isOpen, type Link, touched } from "../graph";
import { portName } from "../ports";
import { useAction, useCredentials, usePublicChain, useTor, useTunnel } from "../store";
import {
  Amount,
  Button,
  CopyRow,
  IconButton,
  KindMark,
  kinds,
  Row,
  Section,
  StatusDot,
  sats,
  Tabs,
} from "../ui";
import { ActionForm, Actions } from "./Actions";
import { Config } from "./Config";
import type { DockTab } from "./Dock";
import { OpenHoldInvoices } from "./Hold";
import { LightningNodeConnect } from "./Lnc";
import { PaymentList } from "./Payments";
import { QrToggle } from "./Qr";
import { SeedPhrase } from "./Seed";
import { TorIcon } from "./TorIcon";

const tabs = ["info", "connect", "actions", "payments", "config"] as const;
export type InspectorTab = (typeof tabs)[number];

interface RouteProps {
  /** Payments of the whole network, once loaded. */
  payments?: Route[];
  route?: Route;
  onRoute: (route?: Route) => void;
}

interface NodeProps {
  network: string;
  node: NodeState;
}

interface InspectorProps extends NodeProps, RouteProps {
  /** Other Lightning nodes of the network. */
  peers: string[];
  links: Link[];
  /** Its channels with nodes outside this network. */
  outside: Link[];
  onCloseChannel: (link: Link) => void;
  tab: InspectorTab;
  onTab: (tab: InspectorTab) => void;
  onChannel: (id: string) => void;
  onPaid: (hash: string) => void;
  onDock: (type: DockTab["type"], node: string) => void;
  onClose: () => void;
}

export function NodeInspector({
  network,
  node,
  peers,
  links,
  outside,
  onCloseChannel,
  tab: picked,
  onTab,
  onChannel,
  onPaid,
  onDock,
  onClose,
  payments,
  route,
  onRoute,
}: InspectorProps) {
  const running = node.status === "running";
  const holds = !!node.capabilities?.hold_invoices;
  const available: readonly InspectorTab[] =
    node.kind === "bitcoind" ? tabs.filter((t) => t !== "payments") : tabs;
  const tab = available.includes(picked) ? picked : "info";
  const own = payments?.filter((p) => touched(p).has(node.name));
  return (
    <>
      <header className="flex items-center gap-2.5 pt-3.5 pr-2.5 pb-1.5 pl-4">
        <StatusDot status={node.status} />
        <h2 className="truncate text-[15px] font-semibold">{node.name}</h2>
        <KindMark kind={node.kind} />
        <span className="flex-1" />
        <IconButton
          icon={SquareTerminal}
          label="Open terminal"
          disabled={node.status === "stopped"}
          onClick={() => onDock("terminal", node.name)}
        />
        <IconButton icon={ScrollText} label="Show logs" onClick={() => onDock("logs", node.name)} />
        <IconButton icon={X} label="Close panel" onClick={onClose} />
      </header>
      <Tabs label={node.name} tabs={available} value={tab} onChange={onTab} />
      <div role="tabpanel" aria-label={tab} className="min-h-0 flex-1 overflow-y-auto">
        {node.error && (
          <p className="border-b border-line px-4 py-3 break-words text-warn select-text">
            {node.error}
          </p>
        )}
        {tab === "info" && (
          <>
            <Info node={node} links={links} onChannel={onChannel}>
              {outside.length > 0 && (
                <OutsideChannels links={outside} running={running} onClose={onCloseChannel} />
              )}
            </Info>
            {node.capabilities?.seed_phrase && (
              <SeedPhrase network={network} node={node.name} running={running} />
            )}
          </>
        )}
        {tab === "config" && (
          <Config network={network} node={node.name} running={node.status !== "stopped"} />
        )}
        {(tab === "connect" || tab === "actions" || tab === "payments") && !running && (
          <p className="p-4 text-muted">Start this node to use it.</p>
        )}
        {tab === "connect" && running && <Connect network={network} node={node} />}
        {tab === "actions" &&
          running &&
          (node.kind === "bitcoind" ? (
            <Miner network={network} />
          ) : (
            <>
              {holds && <OpenHoldInvoices network={network} node={node.name} />}
              <Actions
                network={network}
                node={node.name}
                peers={peers}
                holds={holds}
                onPaid={onPaid}
              />
            </>
          ))}
        {tab === "payments" && running && (
          <Section title="Latest payments">
            <PaymentList payments={own} node={node.name} shown={route} onShow={onRoute} />
          </Section>
        )}
      </div>
    </>
  );
}

function Info({
  node,
  links,
  onChannel,
  children,
}: Pick<InspectorProps, "node" | "links" | "onChannel"> & {
  /** Shown after the channels. */
  children?: ReactNode;
}) {
  return (
    <>
      <Section title="Balance">
        {node.kind !== "bitcoind" && (
          <Row label="Lightning">{sats(node.balance.lightning_sat)} sat</Row>
        )}
        <Row label="On-chain">{sats(node.balance.onchain_sat)} sat</Row>
        <Row label="Spendable on-chain">{sats(node.balance.onchain_spendable_sat)} sat</Row>
      </Section>
      {node.kind !== "bitcoind" && (
        <Section title="Channels">
          {links.length ? (
            <ul className="-mx-2 flex flex-col">
              {links.map((l) => {
                const outgoing = l.from === node.name;
                const mine = outgoing ? l.channel.local_msat : l.channel.remote_msat;
                return (
                  <li key={l.id}>
                    <button
                      type="button"
                      onClick={() => onChannel(l.id)}
                      className="flex h-8 w-full items-center gap-2 rounded-md px-2 hover:bg-hover"
                    >
                      <span className="flex-1 truncate text-left">{outgoing ? l.to : l.from}</span>
                      <span className="text-muted tabular-nums">
                        {l.channel.state === "active"
                          ? `${sats(mine / 1000)} / ${sats(l.channel.capacity_sat)}`
                          : l.channel.state}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="text-muted">
              No channels yet. Drag from a dot on this node to one on another.
            </p>
          )}
        </Section>
      )}
      {children}
      <Section title="Node">
        <Row label="Implementation">{kinds[node.kind].label}</Row>
        <Row label="Status">{node.status}</Row>
        {node.block_height !== null && <Row label="Block height">{sats(node.block_height)}</Row>}
        <Row label="Version">{node.version}</Row>
        {node.info && <CopyRow label="Public key" value={node.info.pubkey} />}
      </Section>
    </>
  );
}

/** The canvas has no place for these, because it only shows this network. */
function OutsideChannels({
  links,
  running,
  onClose,
}: {
  links: Link[];
  running: boolean;
  onClose: (link: Link) => void;
}) {
  return (
    <Section title="Channels outside this network">
      <ul className="flex flex-col gap-1">
        {links.map((link) => (
          <li key={link.id} className="flex h-8 items-center gap-2">
            <span
              title={link.channel.peer_pubkey}
              className="flex-1 truncate font-mono text-[12px]"
            >
              {link.to}
            </span>
            <span className="text-muted tabular-nums">
              {link.channel.state === "active"
                ? `${sats(link.channel.local_msat / 1000)} / ${sats(link.channel.capacity_sat)}`
                : link.channel.state}
            </span>
            <IconButton
              icon={Unplug}
              label={`Close channel with ${link.to}`}
              disabled={!running || !isOpen(link.channel) || !link.channel.funding_outpoint}
              onClick={() => onClose(link)}
            />
          </li>
        ))}
      </ul>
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

/** The pages that Lightning Terminal serves. */
function WebAccess({ network, node, web }: NodeProps & { web: WebInterface }) {
  const open = useAction(api.openWeb);
  return (
    <Section title="Web interface">
      <CopyRow label="Address" value={web.url} />
      <CopyRow label="Password" value={web.password} />
      <Button
        icon={ExternalLink}
        busy={open.pending}
        onClick={() => open.run([network, node.name])}
      >
        Open {kinds[node.kind].label}
      </Button>
    </Section>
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
        busy={turnOff.pending}
        disabled={turnOn.pending}
        onClick={() => turnOff.run([node.name])}
      >
        Turn off and restart node
      </Button>
    </Section>
  );
}

function Connect({ network, node }: NodeProps) {
  const credentials = useCredentials(network, node.name, true);
  const remote = !!node.capabilities?.remote_port;
  const tunnel = useRef<HTMLDivElement>(null);
  const hadTunnel = useRef(node.tunnel);
  // It can be opened from elsewhere, such as the menu of the node, and is below the fold.
  useEffect(() => {
    if (node.tunnel && !hadTunnel.current)
      tunnel.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    hadTunnel.current = node.tunnel;
  }, [node.tunnel]);
  const peer =
    node.info && node.ports[9735] ? `${node.info.pubkey}@127.0.0.1:${node.ports[9735]}` : undefined;
  const ports = Object.entries(node.ports).filter(
    // Already shown as the address of the web interface.
    ([, outside]) => !node.web?.url.endsWith(`:${outside}`),
  );
  return (
    <>
      {node.web && <WebAccess network={network} node={node} web={node.web} />}
      <Section title="Addresses on this computer">
        {ports.map(([inside, outside]) =>
          Number(inside) === 9735 && peer ? (
            <CopyRow key={inside} label="Peer address" value={peer} />
          ) : (
            <CopyRow
              key={inside}
              label={portName(Number(inside))}
              // Core Lightning's certificates are not valid for the IP address.
              value={`${node.kind === "cln" ? "localhost" : "127.0.0.1"}:${outside}`}
            />
          ),
        )}
      </Section>
      <Section title="Credentials">
        {credentials.isPending && <p className="text-muted">Loading…</p>}
        {credentials.error && (
          <p className="break-words text-warn select-text">{String(credentials.error)}</p>
        )}
        {credentials.data?.map((c) => (
          <CopyRow key={c.label} label={c.label} value={c.value} />
        ))}
      </Section>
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

function Miner({ network }: { network: string }) {
  const [blocks, setBlocks] = useState(6);
  const mine = useAction(api.mine, (height) => `Mined to height ${height}`);
  return (
    <Section title="Mine">
      <ActionForm
        submit="Mine blocks"
        busy={mine.pending}
        onSubmit={() => mine.run([network, blocks])}
      >
        <Amount label="Number of blocks" unit="blocks" value={blocks} onChange={setBlocks} />
      </ActionForm>
    </Section>
  );
}

export type ChannelAction = "pay" | "close";

interface ChannelProps extends RouteProps {
  link: Link;
  /** Whether a payment can go through it now. */
  payable: boolean;
  /** Whether it can be closed now, by the node that opened it. */
  closable: boolean;
  onAct: (action: ChannelAction) => void;
  onClose: () => void;
}

export function ChannelInspector({
  link,
  payable,
  closable,
  onAct,
  payments,
  route,
  onRoute,
  onClose,
}: ChannelProps) {
  const { channel, from, to } = link;
  const isPublic = usePublicChain();
  const share = channel.capacity_sat ? channel.local_msat / 10 / channel.capacity_sat : 0;
  return (
    <div className="overflow-y-auto">
      <header className="flex h-13 items-center gap-2 border-b border-line pr-2.5 pl-4">
        <h2 className="flex-1 truncate text-[15px] font-semibold">
          {from} → {to}
        </h2>
        <span className="text-muted">{channel.state}</span>
        <IconButton icon={X} label="Close panel" onClick={onClose} />
      </header>
      <Section title="Balance">
        <div className="flex justify-between gap-4 tabular-nums">
          {[
            { name: from, msat: channel.local_msat },
            { name: to, msat: channel.remote_msat },
          ].map(({ name, msat }, i) => (
            <p key={i} className={`min-w-0 select-text ${i ? "text-right" : ""}`}>
              <span className="block truncate text-muted">{name}</span>
              <span className="text-[15px] font-semibold">{sats(msat / 1000)}</span> sat
            </p>
          ))}
        </div>
        <div aria-hidden className="h-1.5 overflow-hidden rounded-full bg-muted/30">
          <div className="h-full bg-accent" style={{ width: `${share}%` }} />
        </div>
        <div className="grid grid-cols-2 gap-2 pt-1">
          <Button icon={ArrowUpRight} disabled={!payable} onClick={() => onAct("pay")}>
            Send payment
          </Button>
          <Button icon={Unplug} disabled={!closable} onClick={() => onAct("close")}>
            Close channel
          </Button>
        </div>
        {channel.state === "closing" && (
          <p className="text-muted">
            It goes away once the money is back on-chain.
            {!isPublic && " Mine more blocks if it stays."}
          </p>
        )}
        {isPublic && channel.state === "pending" && (
          <p className="text-muted">
            It opens after a few blocks. Mutinynet has one every 30 seconds.
          </p>
        )}
        {isOpen(channel) && !closable && (
          <p className="text-muted">Start {from} to close this channel.</p>
        )}
      </Section>
      <Section title="Details">
        <Row label="Capacity">{sats(channel.capacity_sat)} sat</Row>
        <Row label="Opened by">{from}</Row>
        {channel.short_id && <Row label="Channel ID">{channel.short_id}</Row>}
        {channel.funding_outpoint ? (
          <CopyRow label="Funding output" value={channel.funding_outpoint} />
        ) : (
          <p className="text-muted">Not broadcast yet.</p>
        )}
      </Section>
      <Section title="Payments through this channel">
        <PaymentList
          payments={payments?.filter((p) => flow(p, link))}
          shown={route}
          onShow={onRoute}
        />
      </Section>
    </div>
  );
}
