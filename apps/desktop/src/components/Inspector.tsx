import { ArrowUpRight, ExternalLink, ScrollText, SquareTerminal, Unplug, X } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { NodeState } from "../bindings/NodeState";
import type { Route } from "../bindings/Route";
import type { WebInterface } from "../bindings/WebInterface";
import { flow, isOpen, type Link, touched } from "../graph";
import { useAction } from "../store";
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
import { Connection } from "./Connection";
import type { DockTab } from "./Dock";
import { OpenHoldInvoices } from "./Hold";
import { PaymentList } from "./Payments";
import { hasServices, Services } from "./Services";

const tabs = ["info", "connect", "services", "actions", "payments", "config"] as const;
export type InspectorTab = (typeof tabs)[number];

interface PaymentProps {
  /** Payments of the whole network, once loaded. */
  payments?: Route[];
  /** The hash of the picked one. */
  shown?: string;
  onShow: (hash?: string) => void;
}

interface NodeProps {
  network: string;
  node: NodeState;
}

interface InspectorProps extends NodeProps, PaymentProps {
  /** Other Lightning nodes of the network. */
  peers: string[];
  links: Link[];
  tab: InspectorTab;
  onTab: (tab: InspectorTab) => void;
  onChannel: (id: string) => void;
  onDock: (type: DockTab["type"], node: string) => void;
  onClose: () => void;
}

export function NodeInspector({
  network,
  node,
  peers,
  links,
  tab: picked,
  onTab,
  onChannel,
  onDock,
  onClose,
  payments,
  shown,
  onShow,
}: InspectorProps) {
  const running = node.status === "running";
  const holds = !!node.capabilities?.hold_invoices;
  const available = tabs.filter(
    (t) =>
      (t !== "payments" || node.kind !== "bitcoind") && (t !== "services" || hasServices(node)),
  );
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
        {tab === "info" && <Info node={node} links={links} onChannel={onChannel} />}
        {tab === "config" && (
          <Config network={network} node={node.name} running={node.status !== "stopped"} />
        )}
        {tab !== "info" && tab !== "config" && !running && (
          <p className="p-4 text-muted">Start this node to use it.</p>
        )}
        {tab === "connect" && running && <Connect network={network} node={node} />}
        {tab === "services" && <Services key={node.name} network={network} node={node} />}
        {tab === "actions" &&
          running &&
          (node.kind === "bitcoind" ? (
            <Miner network={network} />
          ) : (
            <>
              {holds && <OpenHoldInvoices network={network} node={node.name} />}
              <Actions network={network} node={node.name} peers={peers} can={node.capabilities} />
            </>
          ))}
        {tab === "payments" && running && (
          <Section title="Latest payments">
            <PaymentList payments={own} node={node.name} shown={shown} onShow={onShow} />
          </Section>
        )}
      </div>
    </>
  );
}

function Info({ node, links, onChannel }: Pick<InspectorProps, "node" | "links" | "onChannel">) {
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

function Connect({ network, node }: NodeProps) {
  return (
    <>
      {node.web && <WebAccess network={network} node={node} web={node.web} />}
      <Connection key={node.name} network={network} node={node} />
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

interface ChannelProps extends PaymentProps {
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
  shown,
  onShow,
  onClose,
}: ChannelProps) {
  const { channel, from, to } = link;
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
            It goes away once the money is back on-chain. Mine more blocks if it stays.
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
          shown={shown}
          onShow={onShow}
        />
      </Section>
    </div>
  );
}
