import { mockIPC } from "@tauri-apps/api/mocks";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeKind } from "./bindings/NodeKind";

/** Fake data so the UI can be worked on in a plain browser. Never part of a release build. */
const pubkey = (name: string) => `02${[...name].map((c) => c.charCodeAt(0).toString(16)).join("").padEnd(64, "a")}`;

const node = (name: string, kind: NodeKind, lightning_sat = 0): NetworkState["nodes"][number] => ({
  name,
  kind,
  version: { bitcoind: "31.3", lnd: "v0.22.0-beta", cln: "v26.12.1", "ldk-server": "e355309" }[kind],
  status: "running",
  error: null,
  ports: kind === "bitcoind" ? { 18443: 50001 } : { 9735: 50010, 8080: 50012, 10009: 50011 },
  tunnel: false,
  tor: false,
  capabilities: kind === "bitcoind" ? null : { bolt12: false, splicing: false, hold_invoices: true, remote_port: 8080 },
  info: kind === "bitcoind" ? null : { pubkey: pubkey(name), alias: name, version: "0.22.0-beta", onion: null, block_height: 119, synced: true },
  block_height: 119,
  balance: { onchain_sat: 8_995_882, onchain_spendable_sat: 8_985_882, lightning_sat },
  channels: [],
});

const open = (id: string, peer: string, capacity_sat: number, local: number) => ({
  id,
  funding_outpoint: `${id.repeat(64).slice(0, 64)}:0`,
  peer_pubkey: pubkey(peer),
  capacity_sat,
  local_msat: local * 1000,
  remote_msat: (capacity_sat - local) * 1000,
  state: "active" as const,
  opened_by_us: true,
});

const count = Number(new URLSearchParams(location.search).get("nodes") ?? 0);
const nodes = count
  ? Array.from({ length: count }, (_, i) => {
      const n = node(`lnd-${i + 1}`, "lnd", 500_000);
      if (i + 1 < count) n.channels.push(open(`${i}x`, `lnd-${i + 2}`, 1_000_000, 500_000));
      return n;
    })
  : [node("alice", "lnd", 796_530), node("bob", "lnd", 200_000), node("carol", "cln", 1_500_000), node("bitcoind", "bitcoind")];
if (!count) {
  nodes[0]!.channels.push(open("a", "bob", 1_000_000, 796_530), open("b", "carol", 500_000, 120_000));
  nodes[2]!.channels.push(open("c", "bob", 2_000_000, 1_500_000));
}

/** When the onion address starts to work, a few seconds after turning Tor on. */
let published = 0;

mockIPC(
  (cmd, args) => {
    if (cmd === "list") return [{ name: "demo", nodes: nodes.length, running: nodes.length }, { name: "staging", nodes: 3, running: 0 }];
    if (cmd === "network_state") return { name: "demo", nodes: structuredClone(nodes) };
    const spec = (name: string, kind: NodeKind) => ({ name, kind, version: kind === "lnd" ? "v0.22.0-beta" : kind === "cln" ? "v26.12.1" : "31.3", tor: false, args: [], env: {} });
    if (cmd === "add_node") {
      const { node: added } = args as { node: { name: string; kind: NodeKind } };
      nodes.push(node(added.name, added.kind));
      return null;
    }
    const target = nodes.find((n) => n.name === (args as { node?: string }).node);
    if (target && (cmd === "start_node" || cmd === "stop_node")) target.status = cmd === "start_node" ? "running" : "stopped";
    if (target && cmd === "rename_node") {
      target.name = (args as { name: string }).name;
      target.status = "stopped";
    }
    if (target && cmd === "close_tunnel") target.tunnel = false;
    if (target && (cmd === "tunnel" || cmd === "open_tunnel")) {
      if (cmd === "open_tunnel") target.tunnel = true;
      const host = "sample-words-for-testing.trycloudflare.com";
      const link = `lndconnect://${host}:443?macaroon=${"AgEDbG5kAvgBAwoQ".repeat(24)}`;
      return { url: `https://${host}`, link, secret: { label: "Admin macaroon (hex)", value: "0201036c6e6402f801030a10".repeat(12) } };
    }
    if (target && cmd === "set_tor") {
      target.tor = (args as { on: boolean }).on;
      published = Date.now() + 6000;
    }
    if (target && cmd === "tor") {
      if (Date.now() < published) return null;
      const host = `${"samplewordsfortesting2".repeat(3).slice(0, 55)}d.onion`;
      const link = `lndconnect://${host}:8080?macaroon=${"AgEDbG5kAvgBAwoQ".repeat(24)}`;
      const secret = { label: "Admin macaroon (hex)", value: "0201036c6e6402f801030a10".repeat(12) };
      return { url: `https://${host}:8080`, link, secret, peer: `${pubkey(target.name)}@${host}:9735`, socks: "127.0.0.1:50050" };
    }
    if (cmd === "draft") return { name: "draft", node: [spec("bitcoind", "bitcoind"), spec("alice", "lnd"), spec("bob", "lnd"), spec("carol", "cln")] };
    if (cmd === "draft_node") {
      const { kind, taken } = args as { kind: NodeKind; taken: string[] };
      return spec(["alice", "bob", "carol", "dave", "erin", "frank"].find((n) => !taken.includes(n)) ?? "grace", kind);
    }
    if (cmd === "spec") return { name: "demo", node: nodes.map((n) => spec(n.name, n.kind)) };
    if (cmd === "images")
      return [
        { kind: "bitcoind", repository: "bitcoin/bitcoin", version: "31.3", default_version: "31.3" },
        { kind: "lnd", repository: "lightninglabs/lnd", version: "v0.21.8-beta", default_version: "v0.22.0-beta" },
        { kind: "cln", repository: "elementsproject/lightningd", version: "v26.12.1", default_version: "v26.12.1" },
      ];
    if (cmd === "available_versions") return ["daily-testing-only", "v0.22.0-beta", "v0.21.8-beta", "v0.20.8-beta", "v0.21.7-beta"];
    if (cmd === "credentials")
      return [
        { label: "Admin macaroon (hex)", value: "0201036c6e6402f801030a10".repeat(12) },
        { label: "TLS certificate (base64)", value: "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0t".repeat(9) },
        { label: "Shell command", value: "docker exec -it boltyard-demo--alice lncli --network=regtest" },
      ];
    if (cmd === "create_invoice") return { bolt11: `lnbcrt500u1p4jkmk${"q9x8gf2tvdw0s3jn".repeat(14)}`, payment_hash: "" };
    if (cmd === "open_terminal") {
      const { output } = args as { output: { onmessage: (chunk: Uint8Array) => void } };
      output.onmessage(new TextEncoder().encode("\x1b[2mlncli is set up for this node. Try: lncli getinfo\x1b[0m\r\nalice $ "));
    }
    return null;
  },
  { shouldMockEvents: true },
);
