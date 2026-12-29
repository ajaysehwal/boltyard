import { Channel as Stream, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AutoPay } from "./bindings/AutoPay";
import type { CashuMint } from "./bindings/CashuMint";
import type { LndHub } from "./bindings/LndHub";
import type { Channel } from "./bindings/Channel";
import type { ConnectInfo } from "./bindings/ConnectInfo";
import type { Event } from "./bindings/Event";
import type { Exported } from "./bindings/Exported";
import type { HoldInvoice } from "./bindings/HoldInvoice";
import type { ImageSettings } from "./bindings/ImageSettings";
import type { Imported } from "./bindings/Imported";
import type { ImportPlan } from "./bindings/ImportPlan";
import type { Invoice } from "./bindings/Invoice";
import type { LncSession } from "./bindings/LncSession";
import type { NetworkSpec } from "./bindings/NetworkSpec";
import type { NetworkState } from "./bindings/NetworkState";
import type { NetworkSummary } from "./bindings/NetworkSummary";
import type { NewLncSession } from "./bindings/NewLncSession";
import type { NodeKind } from "./bindings/NodeKind";
import type { NodeSpec } from "./bindings/NodeSpec";
import type { Offer } from "./bindings/Offer";
import type { Payment } from "./bindings/Payment";
import type { PlannedChannel } from "./bindings/PlannedChannel";
import type { Route } from "./bindings/Route";
import type { SetupProgress } from "./bindings/SetupProgress";
import type { Snapshot } from "./bindings/Snapshot";
import type { Statistics } from "./bindings/Statistics";
import type { Template } from "./bindings/Template";
import type { Tor } from "./bindings/Tor";
import type { Tunnel } from "./bindings/Tunnel";
import type { VersionChange } from "./bindings/VersionChange";

/** The only place that talks to the Rust side. */
export const api = {
  list: () => invoke<NetworkSummary[]>("list"),
  create: (spec: NetworkSpec) => invoke<void>("create", { spec }),
  /** A network that is planned but not created, with names and versions from the settings. */
  draft: (name: string, counts: [NodeKind, number][]) =>
    invoke<NetworkSpec>("draft", { name, counts }),
  /** Ready-made networks. */
  templates: () => invoke<Template[]>("templates"),
  draftTemplate: (name: string, template: string) =>
    invoke<NetworkSpec>("draft_template", { name, template }),
  /** Starts a new network, gives every node money and opens the channels. */
  setUp: (
    network: string,
    channels: PlannedChannel[],
    onProgress: (progress: SetupProgress) => void,
  ) => {
    const progress = new Stream<SetupProgress>();
    progress.onmessage = onProgress;
    return invoke<void>("set_up", { network, channels, progress });
  },
  draftNode: (kind: NodeKind, taken: string[]) => invoke<NodeSpec>("draft_node", { kind, taken }),
  spec: (network: string) => invoke<NetworkSpec>("spec", { network }),
  /** With `update`, others move to versions that work with it. See `versionChanges`. */
  addNode: (network: string, node: NodeSpec, update: boolean) =>
    invoke<void>("add_node", { network, node, update }),
  /** What has to change so that these nodes work in one network. */
  versionChanges: (nodes: NodeSpec[]) => invoke<VersionChange[]>("version_changes", { nodes }),
  configureNode: (network: string, node: NodeSpec) =>
    invoke<void>("configure_node", { network, node }),
  /** What nodes of a kind start with, unless they have a command of their own. */
  defaultCommand: (kind: NodeKind) => invoke<string>("default_command", { kind }),
  removeNode: (network: string, node: string) => invoke<void>("remove_node", { network, node }),
  startNode: (network: string, node: string) => invoke<void>("start_node", { network, node }),
  stopNode: (network: string, node: string) => invoke<void>("stop_node", { network, node }),
  restartNode: (network: string, node: string) => invoke<void>("restart_node", { network, node }),
  /** Leaves the node stopped. */
  renameNode: (network: string, node: string, name: string) =>
    invoke<void>("rename_node", { network, node, name }),
  state: (network: string) => invoke<NetworkState>("network_state", { network }),
  up: (network: string) => invoke<void>("up", { network }),
  down: (network: string) => invoke<void>("down", { network }),
  remove: (network: string) => invoke<void>("remove", { network }),
  mine: (network: string, blocks: number) => invoke<number>("mine", { network, blocks }),
  /** Mines a block again and again, `every` so many seconds, or stops with `null`. */
  setAutoMine: (network: string, every: number | null) =>
    invoke<void>("set_auto_mine", { network, every }),
  /** Sends payments between random nodes while the app is open, or stops with `null`. */
  setAutoPay: (network: string, payments: AutoPay | null) =>
    invoke<void>("set_auto_pay", { network, payments }),
  fund: (network: string, node: string, sats: number) =>
    invoke<void>("fund", { network, node, sats }),
  openChannel: (network: string, from: string, to: string, sats: number) =>
    invoke<Channel>("open_channel", { network, from, to, sats }),
  closeChannel: (network: string, node: string, outpoint: string, force: boolean) =>
    invoke<void>("close_channel", { network, node, outpoint, force }),
  createInvoice: (network: string, node: string, sats: number, memo: string, hold: boolean) =>
    invoke<Invoice>("create_invoice", { network, node, sats, memo, hold }),
  /** The latest ones, newest first. */
  holdInvoices: (network: string, node: string) =>
    invoke<HoldInvoice[]>("hold_invoices", { network, node }),
  /** Accepts a payment that is on hold. */
  settleInvoice: (network: string, node: string, hash: string) =>
    invoke<void>("settle_invoice", { network, node, hash }),
  /** Sends a payment that is on hold back, or closes an invoice that nobody has paid. */
  cancelInvoice: (network: string, node: string, hash: string) =>
    invoke<void>("cancel_invoice", { network, node, hash }),
  payInvoice: (network: string, node: string, bolt11: string) =>
    invoke<Payment>("pay_invoice", { network, node, bolt11 }),
  /** Creates a BOLT 12 offer. Without an amount, whoever pays it decides. */
  createOffer: (network: string, node: string, sats: number | null, memo: string) =>
    invoke<Offer>("create_offer", { network, node, sats, memo }),
  /** Reads an offer that `node` is about to pay. */
  decodeOffer: (network: string, node: string, bolt12: string) =>
    invoke<Offer>("decode_offer", { network, node, bolt12 }),
  /** The amount is only for an offer that leaves it open. */
  payOffer: (network: string, node: string, bolt12: string, sats: number | null) =>
    invoke<Payment>("pay_offer", { network, node, bolt12, sats }),
  /** The latest payments, and the way they went. */
  payments: (network: string) => invoke<Route[]>("payments", { network }),
  /** Counts from the first call on. Null until the first reading. */
  statistics: (network: string) => invoke<Statistics | null>("statistics", { network }),
  resetStatistics: (network: string) => invoke<void>("reset_statistics", { network }),
  /** Shows the web interface of a running node in the browser. */
  openWeb: (network: string, node: string) => invoke<void>("open_web", { network, node }),
  /** Null without a tunnel, and until its address works. */
  tunnel: (network: string, node: string) => invoke<Tunnel | null>("tunnel", { network, node }),
  openTunnel: (network: string, node: string) => invoke<Tunnel>("open_tunnel", { network, node }),
  closeTunnel: (network: string, node: string) => invoke<void>("close_tunnel", { network, node }),
  /** Null without Tor, and until its address works. */
  tor: (network: string, node: string) => invoke<Tor | null>("tor", { network, node }),
  /** Restarts the node if it is running. */
  setTor: (network: string, node: string, on: boolean) =>
    invoke<void>("set_tor", { network, node, on }),
  cashu: (network: string, node: string) => invoke<CashuMint>("cashu", { network, node }),
  setCashu: (network: string, node: string, on: boolean) =>
    invoke<void>("set_cashu", { network, node, on }),
  setCashuTunnel: (network: string, node: string, on: boolean) =>
    invoke<void>("set_cashu_tunnel", { network, node, on }),
  lndhub: (network: string, node: string) => invoke<LndHub>("lndhub", { network, node }),
  setLndhub: (network: string, node: string, on: boolean) =>
    invoke<void>("set_lndhub", { network, node, on }),
  setLndhubTunnel: (network: string, node: string, on: boolean) =>
    invoke<void>("set_lndhub_tunnel", { network, node, on }),
  /** Returns the login of the new account. */
  addHubAccount: (network: string, node: string, label: string) =>
    invoke<string>("add_hub_account", { network, node, label }),
  /** Adds test sats without a payment. */
  fundHubAccount: (network: string, node: string, login: string, sats: number) =>
    invoke<void>("fund_hub_account", { network, node, login, sats }),
  /** Restarts the node if it is running. */
  setLnc: (network: string, node: string, on: boolean) =>
    invoke<void>("set_lnc", { network, node, on }),
  /** Every session, also those that have ended, newest first. */
  lncSessions: (network: string, node: string) =>
    invoke<LncSession[]>("lnc_sessions", { network, node }),
  addLncSession: (network: string, node: string, session: NewLncSession) =>
    invoke<LncSession>("add_lnc_session", { network, node, session }),
  revokeLncSession: (network: string, node: string, id: string) =>
    invoke<void>("revoke_lnc_session", { network, node, id }),
  /** Newest first. */
  snapshots: (network: string) => invoke<Snapshot[]>("snapshots", { network }),
  saveSnapshot: (network: string, name: string, layout: string) =>
    invoke<Snapshot>("save_snapshot", { network, name, layout }),
  /** Returns the layout it was saved with. Snapshots from the command line have none. */
  restoreSnapshot: (network: string, name: string) =>
    invoke<string | null>("restore_snapshot", { network, name }),
  renameSnapshot: (network: string, from: string, to: string) =>
    invoke<void>("rename_snapshot", { network, from, to }),
  removeSnapshot: (network: string, name: string) =>
    invoke<void>("remove_snapshot", { network, name }),
  /** Asks where to save an export. False if the user cancels. */
  pickExport: (network: string) => invoke<boolean>("pick_export", { network }),
  /** Writes a network to the file that was picked last. */
  export: (network: string, layout: string) => invoke<Exported>("export", { network, layout }),
  /** Asks for a file and says what importing it would do. Null if the user cancels. */
  pickImport: () => invoke<ImportPlan | null>("pick_import"),
  /** Imports the file that was picked last. */
  import: (name: string) => invoke<Imported>("import", { name }),
  /** Copies a network with its wallets and channels. */
  duplicate: (network: string, name: string) => invoke<void>("duplicate", { network, name }),
  connectInfo: (network: string, node: string) =>
    invoke<ConnectInfo>("connect_info", { network, node }),
  /** Saves the keys of a node as files and returns their folder. */
  saveKeys: (network: string, node: string) => invoke<string>("save_keys", { network, node }),
  /** Opens one of the pages in `ConnectInfo.docs`. */
  openDocs: (kind: NodeKind, label: string) => invoke<void>("open_docs", { kind, label }),
  images: () => invoke<ImageSettings[]>("images"),
  availableVersions: (kind: NodeKind) => invoke<string[]>("available_versions", { kind }),
  setDefaultVersion: (kind: NodeKind, version: string | null) =>
    invoke<void>("set_default_version", { kind, version }),
  pull: (kind: NodeKind, version: string) => invoke<void>("pull", { kind, version }),
  /** Asks GitHub for the latest version. Null if this one is as new. */
  checkForUpdates: () => invoke<string | null>("check_for_updates"),
  /** Shows the latest release in the browser. */
  openDownloads: () => invoke<void>("open_downloads"),
  /** Leaves nodes running that have not stopped yet. */
  quitNow: () => invoke<void>("quit_now"),
};

export const onEvent = (handler: (event: Event) => void) =>
  listen<Event>("engine", ({ payload }) => handler(payload));

/** Null while the networks are stopping, then an error if some of them could not. */
export const onQuitting = (handler: (error: string | null) => void) =>
  listen<string | null>("quitting", ({ payload }) => handler(payload));

let nextStream = 0;

/** Follows a node's logs until the returned function is called. */
export function followLogs(
  network: string,
  node: string,
  onLines: (lines: string[]) => void,
  onError: (error: unknown) => void,
): () => void {
  const id = nextStream++;
  const lines = new Stream<string[]>();
  let open = true;
  lines.onmessage = (batch) => open && onLines(batch);
  const started = invoke<void>("start_logs", { id, network, node, lines });
  started.catch((e) => open && onError(e));
  return () => {
    open = false;
    // Waiting for the start call means a stop can never overtake it and leak the stream.
    started.then(() => invoke("stop_logs", { id })).catch(() => {});
  };
}

export interface TerminalSession {
  write: (data: string) => void;
  resize: (columns: number, rows: number) => void;
  close: () => void;
}

/** Opens a shell in a node's container. `onOutput` gets an empty chunk when the shell ends. */
export function openTerminal(
  network: string,
  node: string,
  onOutput: (chunk: Uint8Array) => void,
  onError: (error: unknown) => void,
): TerminalSession {
  const id = nextStream++;
  const output = new Stream<ArrayBuffer>();
  let open = true;
  output.onmessage = (chunk) => open && onOutput(new Uint8Array(chunk));
  // Chaining keeps keystrokes in order, and nothing overtakes the opening call.
  let last: Promise<unknown> = invoke<void>("open_terminal", { id, network, node, output });
  const then = (command: string, args = {}) => {
    last = last.then(() => invoke(command, { id, ...args }));
    last.catch((e) => open && onError(e));
  };
  last.catch((e) => open && onError(e));
  return {
    write: (data) => then("write_terminal", { data }),
    resize: (columns, rows) => then("resize_terminal", { columns, rows }),
    close: () => {
      open = false;
      last
        .catch(() => {})
        .then(() => invoke("close_terminal", { id }))
        .catch(() => {});
    },
  };
}
