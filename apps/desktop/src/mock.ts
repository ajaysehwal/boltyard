import { mockIPC } from "@tauri-apps/api/mocks";
import type { AutoPay } from "./bindings/AutoPay";
import type { AutoPayTally } from "./bindings/AutoPayTally";
import type { ConnectInfo } from "./bindings/ConnectInfo";
import type { HoldInvoice } from "./bindings/HoldInvoice";
import type { ImportPlan } from "./bindings/ImportPlan";
import type { LncAccess } from "./bindings/LncAccess";
import type { LncSession } from "./bindings/LncSession";
import type { LncStatus } from "./bindings/LncStatus";
import type { NetworkSpec } from "./bindings/NetworkSpec";
import type { NetworkState } from "./bindings/NetworkState";
import type { NewLncSession } from "./bindings/NewLncSession";
import type { Offer } from "./bindings/Offer";
import type { NodeKind } from "./bindings/NodeKind";
import type { NodeSpec } from "./bindings/NodeSpec";
import type { PlannedChannel } from "./bindings/PlannedChannel";
import type { Secret } from "./bindings/Secret";
import type { SetupProgress } from "./bindings/SetupProgress";
import type { Route } from "./bindings/Route";
import type { Snapshot } from "./bindings/Snapshot";
import type { Statistics } from "./bindings/Statistics";
import type { Template } from "./bindings/Template";

/** Fake data so the UI can be worked on in a plain browser. Never part of a release build. */
const random = (seed: string, alphabet: string, length: number) => {
  let state = [...seed].reduce((sum, c) => Math.imul(sum ^ c.charCodeAt(0), 16777619), 2166136261);
  return Array.from({ length }, () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return alphabet[(state >>> 16) % alphabet.length];
  }).join("");
};
const hex = (seed: string, length: number) => random(seed, "0123456789abcdef", length);
const base64 = (seed: string, length: number) =>
  random(seed, "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_", length);
const pubkey = (name: string) => `02${hex(name, 64)}`;
const macaroon = {
  label: "Admin macaroon (hex)",
  value: `0201036c6e6402f801030a10${hex("macaroon", 264)}`,
};
const walletLink = (host: string) =>
  `lndconnect://${host}?macaroon=AgEDbG5kAvgBAwoQ${base64("macaroon", 180)}`;

const secret = (label: string, file: string, formats: Record<string, string>): Secret => ({
  label,
  file,
  formats: Object.entries(formats).map(([label, value]) => ({ label, value })),
});
const pem = (label: string, file: string, kind = "CERTIFICATE") =>
  secret(label, file, {
    PEM: `-----BEGIN ${kind}-----\n${base64(label, 384)}\n-----END ${kind}-----`,
    Base64: `LS0tLS1CRUdJTi${base64(label, 512)}`,
    Hex: `2d2d2d2d2d424547494e20${hex(label, 768)}`,
  });

const macaroons = {
  Admin: "Can do everything.",
  "Read-only": "Can see everything, but change nothing.",
  Invoices: "Can create and see invoices and addresses, but cannot pay.",
  "Hold invoices": "Can create, settle and cancel hold invoices.",
  Router: "Can send payments and find routes.",
  Wallet: "Can use the on-chain wallet.",
  Signer: "Can sign with the keys of the node.",
  "Chain notifier": "Can follow blocks and transactions.",
};
const runes = {
  Full: "Can do everything.",
  "Read-only": "Can see everything, but change nothing.",
  Invoices: "Can create and see invoices, but cannot pay.",
};

/** What the engine says about how to use a node. */
function connectInfo({ name, kind, ports, info }: NetworkState["nodes"][number]): ConnectInfo {
  const address = (label: string, scheme: string, port: number, host = "127.0.0.1") => ({
    label,
    value: `${scheme}${host}:${ports[port] ?? port}`,
  });
  const shell = (client: string) => `docker exec -it boltyard-demo--${name} ${client}`;
  const peer = {
    label: "Peer address",
    value: `${info?.pubkey}@127.0.0.1:${ports[9735]}`,
  };
  if (kind === "bitcoind") {
    const text = (label: string): Secret => ({
      label,
      file: null,
      formats: [{ label: "Text", value: "boltyard" }],
    });
    return {
      addresses: [
        address("RPC", "http://", 18443),
        address("ZMQ blocks", "tcp://", 28334),
        address("ZMQ transactions", "tcp://", 28335),
        address("Peer address", "", 18444),
      ],
      logins: [
        {
          name: "Full",
          about: "Can do everything, including mining.",
          secrets: [text("RPC user"), text("RPC password")],
          links: [
            { label: "RPC URL with login", value: "http://boltyard:boltyard@127.0.0.1:50001" },
          ],
          env: "BITCOIN_RPC_URL=http://127.0.0.1:50001",
          curl: "curl --user boltyard:boltyard http://127.0.0.1:50001",
        },
      ],
      certificates: [],
      shell: shell("bitcoin-cli -regtest"),
      docs: [{ label: "RPC", value: "https://developer.bitcoin.org/reference/rpc/index.html" }],
    };
  }
  if (kind === "cln")
    return {
      addresses: [
        address("gRPC", "", 9736, "localhost"),
        address("REST", "https://", 3010, "localhost"),
        peer,
      ],
      logins: Object.entries(runes).map(([login, about]) => {
        const rune = base64(`rune ${login}`, login === "Full" ? 48 : 136);
        return {
          name: login,
          about,
          secrets: [secret("Rune", "admin.rune", { Text: rune, Hex: hex(login, 96) })],
          links: [
            { label: "Wallet link (REST)", value: `clnrest+https://localhost:3010?rune=${rune}` },
          ],
          env: `CLN_RUNE=${rune}`,
          curl: `curl --header 'Rune: ${rune}' https://localhost:3010/v1/getinfo`,
        };
      }),
      certificates: [
        pem("CA certificate", "ca.pem"),
        pem("Client certificate (gRPC)", "client.pem"),
        pem("Client key (gRPC)", "client-key.pem", "PRIVATE KEY"),
      ],
      shell: shell("lightning-cli --network=regtest"),
      docs: [
        { label: "REST", value: "https://docs.corelightning.org/docs/rest" },
        { label: "gRPC", value: "https://docs.corelightning.org/docs/grpc" },
      ],
    };
  if (kind === "eclair") {
    const api = address("API", "http://", 8080);
    const password = hex(`password ${name}`, 32);
    return {
      addresses: [
        api,
        { label: "WebSocket", value: `${api.value.replace("http", "ws")}/ws` },
        peer,
      ],
      logins: [
        {
          name: "Full",
          about: "Can do everything. The user name is empty.",
          secrets: [secret("Password", "api.password", { Text: password })],
          links: [],
          env: `ECLAIR_NETWORK=regtest\nECLAIR_API_URL=${api.value}\nECLAIR_API_PASSWORD=${password}`,
          curl: `curl --user :${password} --request POST ${api.value}/getinfo`,
        },
      ],
      certificates: [],
      shell: `docker exec -it boltyard-demo--${name} sh -c 'eclair-cli -p $(cat /data/boltyard/password) "$@"' eclair-cli`,
      docs: [{ label: "API", value: "https://acinq.github.io/eclair" }],
    };
  }
  const others = {
    "Lightning Terminal": "Can manage sessions and accounts.",
    "Taproot Assets": "Can do everything with Taproot Assets.",
    Faraday: "Can read reports about channels.",
  };
  return {
    addresses: [address("gRPC", "", 10009), address("REST", "https://", 8080), peer],
    logins: Object.entries({ ...macaroons, ...(kind === "litd" && others) }).map(
      ([login, about]) => {
        const key = `0201036c6e6402f801030a10${hex(login, 264)}`;
        return {
          name: login,
          about,
          secrets: [
            secret("Macaroon", `${login.toLowerCase().replace("-", "")}.macaroon`, {
              Hex: key,
              Base64: `AgEDbG5kAvgBAwoQ${base64(login, 180)}`,
            }),
          ],
          links: ["gRPC", "REST"].map((api) => ({
            label: `LND Connect (${api})`,
            value: `lndconnect://127.0.0.1:${ports[api === "REST" ? 8080 : 10009]}?cert=${base64(login, 300)}`,
          })),
          env: `LND_MACAROON_HEX=${key}`,
          curl: ["Hold invoices", "Signer", "Chain notifier"].includes(login)
            ? null
            : `curl --insecure --header 'Grpc-Metadata-macaroon: ${key}' https://127.0.0.1:${ports[8080]}/v1/getinfo`,
        };
      },
    ),
    certificates: [pem("TLS certificate", "tls.cert")],
    shell: shell("lncli --network=regtest"),
    docs: [{ label: "gRPC and REST", value: "https://lightning.engineering/api-docs/api/lnd/" }],
  };
}

const commands: Record<NodeKind, string> = {
  bitcoind: `bitcoind
  -regtest
  -server
  -txindex
  -rpcbind=0.0.0.0
  -rpcallowip=0.0.0.0/0
  -fallbackfee=0.00001
  -rpcthreads=16
  -rpcworkqueue=256
  -rpcuser={{rpcUser}}
  -rpcpassword={{rpcPass}}
  -zmqpubrawblock=tcp://0.0.0.0:28334
  -zmqpubrawtx=tcp://0.0.0.0:28335
  -zmqpubhashblock=tcp://0.0.0.0:28334
`,
  lnd: `lnd
  --bitcoin.regtest
  --bitcoin.node=bitcoind
  --noseedbackup
  --accept-keysend
  --debuglevel=info
  --trickledelay=500
  --keep-failed-payment-attempts
  --nobootstrap
  --alias={{name}}
  --tlsextradomain={{name}}
  --listen=0.0.0.0:9735
  --rpclisten=0.0.0.0:10009
  --restlisten=0.0.0.0:8080
  --bitcoind.rpchost={{backendName}}:18443
  --bitcoind.rpcuser={{rpcUser}}
  --bitcoind.rpcpass={{rpcPass}}
  --bitcoind.zmqpubrawblock=tcp://{{backendName}}:28334
  --bitcoind.zmqpubrawtx=tcp://{{backendName}}:28335
  --externalip={{name}}:9735
`,
  cln: `lightningd
  --developer
  --dev-bitcoind-poll=1
  --dev-fast-gossip
  --dev-fast-reconnect
  --force-feerates=7000
  --clnrest-host=0.0.0.0
  --grpc-host=0.0.0.0
  --alias={{name}}
  --clnrest-port=3010
  --grpc-port=9736
  --bitcoin-rpcconnect={{backendName}}
  --bitcoin-rpcport=18443
  --bitcoin-rpcuser={{rpcUser}}
  --bitcoin-rpcpassword={{rpcPass}}
  --addr=0.0.0.0:9735
`,
  litd: `litd
  --network=regtest
  --lnd-mode=integrated
  --taproot-assets-mode=integrated
  --loop-mode=disable
  --pool-mode=disable
  --autopilot.disable
  --faraday.faradaydir=/root/.lnd/faraday
  --taproot-assets.tapddir=/root/.lnd/tapd
  --lit-dir=/root/.lnd/lit
  --httpslisten=0.0.0.0:8443
  --insecure-httplisten=0.0.0.0:8444
  --uipassword=boltyard
  --lnd.bitcoin.regtest
  --lnd.bitcoin.node=bitcoind
  --lnd.noseedbackup
  --lnd.accept-keysend
  --lnd.debuglevel=info
  --lnd.trickledelay=500
  --lnd.keep-failed-payment-attempts
  --lnd.nobootstrap
  --lnd.alias={{name}}
  --lnd.tlsextradomain={{name}}
  --lnd.listen=0.0.0.0:9735
  --lnd.rpclisten=0.0.0.0:10009
  --lnd.restlisten=0.0.0.0:8080
  --lnd.bitcoind.rpchost={{backendName}}:18443
  --lnd.bitcoind.rpcuser={{rpcUser}}
  --lnd.bitcoind.rpcpass={{rpcPass}}
  --lnd.bitcoind.zmqpubrawblock=tcp://{{backendName}}:28334
  --lnd.bitcoind.zmqpubrawtx=tcp://{{backendName}}:28335
  --lnd.externalip={{name}}:9735
`,
  eclair: `eclair-node.sh
  -Declair.chain=regtest
  -Declair.node-alias={{name}}
  -Declair.api.enabled=true
  -Declair.api.binding-ip=0.0.0.0
  -Declair.channel.min-depth-blocks=6
  -Declair.api.port=8080
  -Declair.bitcoind.host={{backendName}}
  -Declair.bitcoind.rpcport=18443
  -Declair.bitcoind.rpcuser={{rpcUser}}
  -Declair.bitcoind.rpcpassword={{rpcPass}}
  -Declair.bitcoind.zmqblock=tcp://{{backendName}}:28334
  -Declair.bitcoind.zmqtx=tcp://{{backendName}}:28335
  -Declair.datadir=/data
`,
  "ldk-server": `ldk-server
  --node-network=regtest
  --node-alias={{name}}
  --node-anchor-per-channel-reserve-sats=0
  --log-to-file=false
  --node-listening-addresses=0.0.0.0:9735
  --node-announcement-addresses={{name}}:9735
  --node-grpc-service-address=0.0.0.0:3536
  --bitcoind-rpc-address={{backendName}}:18443
  --bitcoind-rpc-user={{rpcUser}}
  --bitcoind-rpc-password={{rpcPass}}
  --storage-dir-path=/data
`,
};
/** Commands of nodes that do not use the one of Boltyard. */
const changedCommands = new Map<string, string>();

const versions: Record<NodeKind, string> = {
  bitcoind: "31.3",
  lnd: "v0.22.0-beta",
  cln: "v26.12.1",
  litd: "v0.18.0",
  eclair: "0.14.10",
  "ldk-server": "e355309",
};

const ports: { [kind in NodeKind]?: Record<number, number> } = {
  bitcoind: { 18443: 50001 },
  litd: { 9735: 50010, 8080: 50012, 8443: 50013, 8444: 50014, 10009: 50011 },
};

const node = (
  name: string,
  kind: NodeKind,
  lightning_sat = 0,
  onchain_sat = 10_000_000,
): NetworkState["nodes"][number] => ({
  name,
  kind,
  version: versions[kind],
  status: "running",
  error: null,
  ports: ports[kind] ?? { 9735: 50010, 8080: 50012, 10009: 50011 },
  tunnel: false,
  tor: false,
  lnc: kind === "litd",
  cashu: false,
  cashu_running: false,
  lndhub: false,
  lndhub_running: false,
  web: kind === "litd" ? { url: "http://localhost:50014", password: "boltyard" } : null,
  capabilities:
    kind === "bitcoind"
      ? null
      : {
          create_offers: kind === "cln" || kind === "litd" || kind === "eclair",
          pay_offers: kind === "cln" || kind === "eclair",
          splicing: kind === "eclair",
          hold_invoices: kind !== "cln" && kind !== "eclair",
          remote_port: kind === "eclair" ? null : 8080,
          lnc: kind !== "cln" && kind !== "eclair",
          lnc_built_in: kind === "litd",
        },
  info:
    kind === "bitcoind"
      ? null
      : {
          pubkey: pubkey(name),
          alias: name,
          version: "0.22.0-beta",
          onion: null,
          block_height: 144,
          synced: true,
        },
  block_height: 144,
  balance: { onchain_sat, onchain_spendable_sat: Math.max(0, onchain_sat - 10_000), lightning_sat },
  channels: [],
});

const open = (id: string, peer: string, capacity_sat: number, local: number) => ({
  id,
  funding_outpoint: `${hex(id, 64)}:0`,
  short_id: `${id}x1x0`,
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
      const to = (step: number, capacity: number, local: number) =>
        i + step < count &&
        n.channels.push(open(`${i}x${step}`, `lnd-${i + step + 1}`, capacity, local));
      to(1, 1_000_000, 500_000);
      if (i % 2) to(3, 5_000_000, 1_250_000);
      return n;
    })
  : [
      node("alice", "lnd", 870_000, 8_500_000),
      node("bob", "lnd", 750_000),
      node("carol", "cln", 1_880_000, 8_000_000),
      node("dave", "litd", 400_000),
      node("bitcoind", "bitcoind", 0, 215_000_000_000),
    ];
if (!count) {
  nodes[0]!.channels.push(
    open("a", "bob", 1_000_000, 750_000),
    open("b", "carol", 500_000, 120_000),
  );
  nodes[2]!.channels.push(open("c", "bob", 2_000_000, 1_500_000));
  nodes[3]!.channels.push(open("d", "carol", 1_000_000, 400_000));
}

const hop = (channel: string, from: string, to: string, amount_msat: number) => ({
  channel: `${channel}x1x0`,
  from,
  to,
  amount_msat,
});
const payment = (
  minutes: number,
  amount_msat: number,
  fee_msat: number,
  path: ReturnType<typeof hop>[],
): Route => ({
  payment_hash: hex(`payment ${minutes}`, 64),
  from: path[0]!.from,
  to: path.at(-1)!.to,
  created_at: Date.now() / 1000 - minutes * 60,
  amount_msat,
  fee_msat,
  paths: [path],
  complete: true,
  failure: null,
});
const payments: Route[] = [
  {
    ...payment(1, 200_000_000, 0, [hop("a", "alice", "bob", 200_000_200)]),
    to: "carol",
    failure: {
      reason: "bob did not have enough balance to pass this on",
      at: { from: "bob", to: "carol", channel: "cx1x0" },
    },
  },
  payment(2, 80_000_000, 1080, [
    hop("b", "alice", "carol", 80_001_080),
    hop("c", "carol", "bob", 80_000_000),
  ]),
  {
    ...payment(5, 3_000_000_000, 0, [hop("c", "carol", "bob", 0)]),
    paths: [],
    complete: false,
    failure: { reason: "carol did not have enough balance in active channels", at: null },
  },
  payment(9, 250_000_000, 0, [hop("a", "alice", "bob", 250_000_000)]),
  payment(14, 25_000_000, 1025, [
    hop("c", "bob", "carol", 25_001_025),
    hop("b", "carol", "alice", 25_000_000),
  ]),
  {
    ...payment(22, 40_000_000, 0, [hop("c", "carol", "bob", 40_000_000)]),
    to: "alice",
    complete: false,
    failure: { reason: "carol does not remember why", at: null },
  },
  payment(31, 500_000_000, 0, [hop("c", "carol", "bob", 500_000_000)]),
];

const words = "blur shift amateur truly style slot length used always decorate";
const past = (hours: number) => Date.now() / 1000 - hours * 3600;
const session = (
  id: string,
  label: string,
  access: LncAccess,
  status: LncStatus,
  created_at: number,
  days: number,
  ended_at: number | null = null,
): LncSession => ({
  id,
  label,
  access,
  status,
  phrase: status === "waiting" ? words : null,
  mailbox: "mailbox.terminal.lightning.today:443",
  created_at,
  pair_before: created_at + 600,
  expires_at: created_at + days * 86400,
  ended_at,
});
let sessions = [
  session("1", "Shop dashboard", "read-only", "paired", past(5), 30),
  session("2", "Zeus on my phone", "admin", "paired", past(50), 90),
  session("3", "Checkout test", "admin", "revoked", past(75), 7, past(26)),
  session("4", "Old laptop", "read-only", "unused", past(80), 7, past(80) + 600),
];

type HoldRequest = {
  node: string;
  sats: number;
  memo: string;
  hold: boolean;
};
const held = (
  sats: number,
  memo: string,
  status: HoldInvoice["status"],
  can_settle = true,
): HoldInvoice & { node: string } => ({
  node: "alice",
  bolt11: `lnbcrt${sats}`,
  payment_hash: hex(memo || `${sats}`, 64),
  amount_msat: sats * 1000,
  memo,
  status,
  can_settle,
});
let holds = [
  held(50_000, "", "waiting"),
  held(120_000, "Order 1042", "held"),
  held(2_500_000, "Deposit for the spring workshop", "held", false),
];

let snapshots: (Snapshot & { layout?: string })[] = [
  { name: "force-close-ready", created_at: past(1), size_bytes: 24_300_000 },
  { name: "channels-open", created_at: past(3), size_bytes: 21_800_000 },
  { name: "funded", created_at: past(52), size_bytes: 19_600_000 },
];

/** The real templates. They are simple enough to be read without a TOML parser. */
const files = import.meta.glob<string>("../../../crates/engine/templates/*.toml", {
  query: "?raw",
  import: "default",
  eager: true,
});
const templates = ["first-payment", "routed-payment", "mixed", "shop"]
  .concat("split-payment", "no-liquidity", "large")
  .map((id): Template => {
    const text = files[`../../../crates/engine/templates/${id}.toml`]!;
    const json = text
      .replace(/(\d)_(?=\d)/g, "$1")
      .replace(/(\w+) = /g, '"$1": ')
      .replace(/,(?=\s*\])/g, "")
      .trim()
      .replace(/\n(?=")/g, ",\n");
    const { channel, ...rest } = JSON.parse(`{${json}}`) as Template;
    return { ...rest, id, channel: channel.map((c) => ({ ...c, push_sat: c.push_sat ?? 0 })) };
  });

const create = node;

/** Networks that were created here, apart from those that are always there. */
const built = new Map<string, NetworkState>();
const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

/** With `?setup=fail`, the second round of channels fails. */
async function setUp(
  network: (typeof networks)[number],
  channels: PlannedChannel[],
  report: (progress: SetupProgress) => void,
) {
  const state = built.get(network.name)!;
  report({ step: "starting" });
  await wait(1500);
  network.running = network.nodes;
  for (const n of state.nodes) n.status = "running";
  report({ step: "funding" });
  await wait(1200);
  for (let done = 0; done < channels.length; done++) {
    report({ step: "opening", done, total: channels.length });
    await wait(700);
    if (done && location.search.includes("setup=fail"))
      throw `the channel from ${channels[done]!.from} to ${channels[done]!.to} failed: timed out waiting for both ends to activate the channel`;
    const { from, to, capacity_sat, push_sat } = channels[done]!;
    const channel = open(`${network.name}${done}`, to, capacity_sat, capacity_sat - push_sat);
    state.nodes.find((n) => n.name === from)!.channels.push(channel);
  }
  report({ step: "announcing" });
  await wait(1200);
}

let networks = [
  { name: "demo", nodes: 5, running: 5, error: null },
  { name: "staging", nodes: 4, running: 0, error: null },
];

const imports: Record<ImportPlan["source"], ImportPlan> = {
  polar: {
    source: "polar",
    name: "my-lab",
    created_at: null,
    size_bytes: 20_400_000,
    nodes: [
      { name: "bitcoind", was: "backend1", kind: "bitcoind", version: "30.0" },
      { name: "alice", was: null, kind: "lnd", version: "v0.20.0-beta" },
      { name: "bob", was: null, kind: "cln", version: "v25.12.1" },
    ],
    notes: [
      {
        kind: "changed",
        text: "bob moves from Core Lightning 25.12 to 25.12.1, which fixes a bug that kept it from spending its coins.",
      },
      {
        kind: "left-out",
        text: "dave, a Lightning Terminal node. Others keep their channels to it, but cannot use them.",
      },
      {
        kind: "changed",
        text: "The nodes keep their keys. Do not run this network in Polar, or a second import of it, at the same time, or their channels can be closed.",
      },
    ],
  },
  boltyard: {
    source: "boltyard",
    name: "demo-2",
    created_at: past(3),
    size_bytes: 41_000_000,
    nodes: [
      { name: "bitcoind", was: null, kind: "bitcoind", version: "31.3" },
      { name: "alice", was: null, kind: "lnd", version: "example.com/somebody/patched-lnd:latest" },
      { name: "carol", was: null, kind: "cln", version: "v26.12.1" },
    ],
    notes: [
      {
        kind: "warning",
        text: "alice runs its own Docker image, example.com/somebody/patched-lnd:latest.",
      },
    ],
  },
};

/** Adds a stopped network with these nodes. */
function add(name: string, planned: { name: string; kind: NodeKind }[]) {
  networks.push({ name, nodes: planned.length, running: 0, error: null });
  const nodes = planned.map((n) => ({ ...create(n.name, n.kind), status: "stopped" as const }));
  built.set(name, {
    name,
    mine_every: null,
    next_block_at: null,
    payments: null,
    payment_tally: null,
    nodes,
  });
}

/** Seconds between automatic blocks, by network. */
const mineEvery = new Map<string, number | null>();
let nextBlock = 0;
const mineOne = () => nodes.forEach((n) => (n.block_height = (n.block_height ?? 0) + 1));
let miner: ReturnType<typeof setInterval> | undefined;

let autoPay: AutoPay | null = null;
let tally: AutoPayTally | null = null;
let payer: ReturnType<typeof setInterval> | undefined;
let counted: Statistics | null = null;
let countedSince = 0;
function addPayment(from: string, to: string, msat: number, failed: boolean) {
  if (!counted) return;
  const step = Math.floor((Date.now() - countedSince) / 5000);
  while (counted.history.length <= step) counted.history.push({ paid: 0, failed: 0 });
  const [payer, receiver] = [from, to].map((name) => counted!.nodes.find((n) => n.name === name)!);
  if (failed) {
    counted.failed++;
    payer!.failed++;
    counted.history[step]!.failed++;
    return;
  }
  counted.paid++;
  counted.amount_msat += msat;
  counted.history[step]!.paid++;
  payer!.sent++;
  receiver!.received++;
}

/** Sends over a random channel of the demo network, if the settings allow it. */
function payOnce({ min_sat, max_sat, from, to }: AutoPay) {
  const all = nodes.flatMap((n) =>
    n.channels.flatMap((c) => {
      const peer = nodes.find((p) => p.info?.pubkey === c.peer_pubkey)!;
      return [
        { from: n.name, to: peer.name, channel: c, way: 1 },
        { from: peer.name, to: n.name, channel: c, way: -1 },
      ];
    }),
  );
  const fits = (names: string[] | undefined, name: string) =>
    !names?.length || names.includes(name);
  const usable = all.filter((p) => fits(from, p.from) && fits(to, p.to));
  const picked = usable[Math.floor(Math.random() * usable.length)];
  tally ??= { paid: 0, skipped: 0, failed: 0, last: null };
  const amount_sat = min_sat + Math.floor(Math.random() * (max_sat - min_sat + 1));
  const { channel, way } = picked ?? {};
  const left = channel ? (way === 1 ? channel.local_msat : channel.remote_msat) : 0;
  const names = { from: picked?.from ?? "alice", to: picked?.to ?? "bob", amount_sat };
  if (!channel || channel.state !== "active" || left < amount_sat * 1000) {
    const reason = "no channels with enough balance on the way";
    tally = {
      ...tally,
      skipped: tally.skipped + 1,
      last: { ...names, outcome: "skipped", reason },
    };
    return;
  }
  addPayment(names.from, names.to, amount_sat * 1000, Math.random() < 0.1);
  channel.local_msat -= way! * amount_sat * 1000;
  channel.remote_msat += way! * amount_sat * 1000;
  tally = { ...tally, paid: tally.paid + 1, last: { ...names, outcome: "paid", reason: null } };
}

/** Pays from alice through carol to bob, which moves the balances on the way. */
function paySample() {
  const paid = payments.find((p) => !p.failure)!;
  for (const { from, channel: id, amount_msat } of paid.paths.flat())
    for (const { name, channels } of nodes)
      for (const channel of channels.filter((c) => c.short_id === id)) {
        const way = name === from ? 1 : -1;
        channel.local_msat -= way * amount_msat;
        channel.remote_msat += way * amount_msat;
      }
  return { ...paid, held: false };
}

/** When the onion address starts to work, a few seconds after turning Tor on. */
let published = 0;

const offers = new Map<string, Offer>();

mockIPC(
  async (cmd, args) => {
    if (cmd === "list")
      return networks.map((n) =>
        n.name === "demo"
          ? {
              ...n,
              nodes: nodes.length,
              running: nodes.filter((n) => n.status !== "stopped").length,
            }
          : n,
      );
    const picked = networks.find((n) => n.name === (args as { network?: string }).network);
    if (picked && (cmd === "up" || cmd === "down"))
      return new Promise((done) =>
        setTimeout(() => {
          const status = cmd === "up" ? "running" : "stopped";
          const own = picked.name === "demo" ? nodes : built.get(picked.name)?.nodes;
          for (const n of own ?? []) n.status = status;
          done((picked.running = cmd === "up" ? picked.nodes : 0));
        }, 1500),
      );
    if (cmd === "mine") {
      for (let i = 0; i < (args as { blocks: number }).blocks; i++) mineOne();
      return nodes[0]!.block_height;
    }
    if (cmd === "set_auto_mine") {
      const { every } = args as { every: number | null };
      mineEvery.set(picked!.name, every);
      clearInterval(miner);
      const plan = () => (nextBlock = Date.now() + every! * 1000);
      if (every) {
        plan();
        miner = setInterval(() => (mineOne(), plan()), every * 1000);
      }
    }
    if (cmd === "reset_statistics") counted = null;
    if (cmd === "statistics") {
      if (!counted) countedSince = Date.now();
      counted ??= {
        seconds: 0,
        paid: 0,
        failed: 0,
        amount_msat: 0,
        fee_msat: 0,
        missed: location.search.includes("missed"),
        nodes: nodes.map((n) => ({
          name: n.name,
          kind: n.kind,
          sent: 0,
          failed: 0,
          received: 0,
          routed: 0,
          earned_msat: 0,
          cpu_percent: null,
          memory_bytes: {
            bitcoind: 69e6,
            lnd: 118e6,
            cln: 414e6,
            litd: 240e6,
            eclair: 275e6,
            "ldk-server": 6e6,
          }[n.kind],
        })),
        history: [],
      };
      counted.seconds = Math.floor((Date.now() - countedSince) / 1000);
      const step = Math.floor(counted.seconds / 5);
      while (counted.history.length <= step) counted.history.push({ paid: 0, failed: 0 });
      for (const n of counted.nodes) n.cpu_percent = 0.5 + Math.random() * 4;
      return structuredClone(counted);
    }
    if (cmd === "set_auto_pay") {
      const { payments } = args as { payments: AutoPay | null };
      if (payments && !autoPay) tally = null;
      autoPay = payments;
      clearInterval(payer);
      if (payments) {
        payOnce(payments);
        payer = setInterval(() => payOnce(payments), payments.every * 1000);
      }
    }
    if (cmd === "remove") networks = networks.filter((n) => n !== picked);
    if (cmd === "create") {
      const { name, node } = (args as { spec: NetworkSpec }).spec;
      add(name, node);
    }
    const plan = imports[location.search.includes("import=boltyard") ? "boltyard" : "polar"];
    if (cmd === "pick_import") return plan;
    if (cmd === "import") {
      const { name } = args as { name: string };
      const positions = { alice: [50, 100], bob: [300, 200], bitcoind: [175, 400] };
      return wait(1500).then(() => (add(name, plan.nodes), { name, layout: null, positions }));
    }
    if (cmd === "pick_export") return true;
    if (cmd === "export") return wait(2500).then(() => ({ path: "", size_bytes: 25_100_000 }));
    if (cmd === "duplicate")
      return wait(2500).then(() => add((args as { name: string }).name, nodes));
    if (cmd === "snapshots") return picked === networks[0] ? snapshots : [];
    if (cmd === "save_snapshot") {
      const { name, layout } = args as { name: string; layout: string };
      const saved = { name, created_at: past(0), size_bytes: 25_100_000, layout };
      return new Promise((done) =>
        setTimeout(() => done(((snapshots = [saved, ...snapshots]), saved)), 2500),
      );
    }
    if (cmd === "restore_snapshot") {
      const saved = snapshots.find((s) => s.name === (args as { name: string }).name);
      return new Promise((done) => setTimeout(() => done(saved?.layout ?? null), 2500));
    }
    if (cmd === "rename_snapshot") {
      const { from, to } = args as { from: string; to: string };
      snapshots = snapshots.map((s) => (s.name === from ? { ...s, name: to } : s));
    }
    if (cmd === "remove_snapshot")
      snapshots = snapshots.filter((s) => s.name !== (args as { name: string }).name);
    if (cmd === "payments") return payments;
    if (cmd === "pay_invoice") return paySample();
    if (cmd === "create_offer") {
      const { sats, memo } = args as { sats: number | null; memo: string };
      const bolt12 = `lno1${random(`offer-${sats}`, "qpzry9x8gf2tvdw0s3jn54khce6mua7l", 420)}`;
      const offer = { bolt12, amount_msat: sats && sats * 1000, description: memo };
      offers.set(bolt12, offer);
      return offer;
    }
    if (cmd === "decode_offer") {
      const offer = offers.get((args as { bolt12: string }).bolt12);
      if (!offer) throw "this is not a valid BOLT 12 offer";
      return offer;
    }
    if (cmd === "pay_offer") {
      const { bolt12, sats } = args as { bolt12: string; sats: number | null };
      const amount_msat = offers.get(bolt12)!.amount_msat ?? sats! * 1000;
      return { ...payments.find((p) => !p.failure), amount_msat, held: false };
    }
    if (cmd === "hold_invoices")
      return holds.filter((h) => h.node === (args as { node: string }).node);
    if (cmd === "settle_invoice" || cmd === "cancel_invoice") {
      const { hash } = args as { hash: string };
      holds = holds.filter((h) => h.payment_hash !== hash);
      return null;
    }
    if (cmd === "templates") return templates;
    if (cmd === "set_up") {
      const { channels, progress } = args as {
        channels: PlannedChannel[];
        progress: { onmessage: (progress: SetupProgress) => void };
      };
      return setUp(picked!, channels, (p) => progress.onmessage(p));
    }
    if (cmd === "network_state" && built.has(picked?.name ?? ""))
      return {
        ...structuredClone(built.get(picked!.name)),
        mine_every: mineEvery.get(picked!.name) ?? null,
        next_block_at: mineEvery.get(picked!.name) ? nextBlock : null,
      };
    if (cmd === "network_state") {
      const away = new Set(nodes.filter((n) => n.status !== "running").map((n) => n.info?.pubkey));
      const state = (n: (typeof nodes)[number], c: (typeof n.channels)[number]) =>
        c.state === "active" && (away.has(n.info?.pubkey) || away.has(c.peer_pubkey))
          ? "inactive"
          : c.state;
      return {
        name: "demo",
        mine_every: mineEvery.get("demo") ?? null,
        next_block_at: mineEvery.get("demo") ? nextBlock : null,
        payments: autoPay,
        payment_tally: tally,
        nodes: nodes.map((n) => ({
          ...structuredClone(n),
          channels: [
            ...n.channels.map((c) => ({ ...c, state: state(n, c) })),
            // Both ends report a channel.
            ...nodes.flatMap((peer) =>
              peer.channels
                .filter((c) => c.peer_pubkey === n.info?.pubkey)
                .map((c) => ({
                  ...c,
                  peer_pubkey: peer.info!.pubkey,
                  local_msat: c.remote_msat,
                  remote_msat: c.local_msat,
                  state: state(peer, c),
                  opened_by_us: false,
                })),
            ),
          ],
        })),
      };
    }
    const spec = (name: string, kind: NodeKind) => ({
      name,
      kind,
      version: versions[kind],
      ...(changedCommands.has(name) && { command: changedCommands.get(name) }),
      tor: false,
      lnc: false,
      cashu: false,
      lndhub: false,
      args: [],
      env: {},
    });
    if (cmd === "version_changes") {
      // Only enough of the rule to show the dialog.
      const { nodes } = args as { nodes: NodeSpec[] };
      const chain = nodes.find((n) => n.kind === "bitcoind");
      const old = nodes.some((n) => n.kind === "eclair") && chain?.version?.startsWith("31");
      if (!chain || !old) return [];
      const lnd = nodes.filter((n) => n.kind === "lnd" && n.version?.startsWith("v0.20"));
      return [{ ...chain, to: "32.1" }, ...lnd.map((n) => ({ ...n, to: "v0.22.0-beta" }))].map(
        ({ name, kind, version, to }) => ({ name, kind, from: version, to }),
      );
    }
    if (cmd === "add_node") {
      const { node: added } = args as { node: { name: string; kind: NodeKind } };
      nodes.push(node(added.name, added.kind, 0, 0));
      return null;
    }
    const target = nodes.find((n) => n.name === (args as { node?: string }).node);
    if (target && (cmd === "start_node" || cmd === "stop_node"))
      target.status = cmd === "start_node" ? "running" : "stopped";
    if (target && cmd === "rename_node") {
      target.name = (args as { name: string }).name;
      target.status = "stopped";
    }
    if (target && cmd === "close_tunnel") target.tunnel = false;
    if (target && (cmd === "tunnel" || cmd === "open_tunnel")) {
      if (cmd === "open_tunnel") target.tunnel = true;
      const host = "sample-words-for-testing.trycloudflare.com";
      return { url: `https://${host}`, link: walletLink(`${host}:443`), secret: macaroon };
    }
    if (target && cmd === "set_tor") {
      target.tor = (args as { on: boolean }).on;
      published = Date.now() + 6000;
    }
    if (target && cmd === "tor") {
      if (Date.now() < published) return null;
      const host = `${random(target.name, "abcdefghijklmnopqrstuvwxyz234567", 55)}d.onion`;
      return {
        url: `https://${host}:8080`,
        link: walletLink(`${host}:8080`),
        secret: macaroon,
        peer: `${pubkey(target.name)}@${host}:9735`,
        socks: "127.0.0.1:50050",
      };
    }
    if (target && cmd === "set_cashu") {
      target.cashu = (args as { on: boolean }).on;
      target.cashu_running = target.cashu && target.status === "running";
      if (!target.cashu) publishedMints.delete(target);
    }
    if (target && cmd === "set_cashu_tunnel") {
      if ((args as { on: boolean }).on) publishedMints.add(target);
      else publishedMints.delete(target);
    }
    if (target && cmd === "cashu")
      return {
        enabled: target.cashu,
        url: target.cashu && target.status === "running" ? "http://127.0.0.1:8085" : null,
        public_url: publishedMints.has(target) ? "https://mint.example.org" : null,
        error: null,
      };
    if (target && cmd === "set_lndhub") {
      target.lndhub = (args as { on: boolean }).on;
      target.lndhub_running = target.lndhub && target.status === "running";
      if (!target.lndhub) publishedHubs.delete(target);
    }
    if (target && cmd === "set_lndhub_tunnel") {
      if ((args as { on: boolean }).on) publishedHubs.add(target);
      else publishedHubs.delete(target);
    }
    if (target && cmd === "add_hub_account") {
      const login = random(`${target.name}${hubAccounts.length}`, "0123456789abcdef", 20);
      hubAccounts.push({ login, label: (args as { label: string }).label, balance_sat: 0 });
      return login;
    }
    if (target && cmd === "fund_hub_account") {
      const { login, sats } = args as { login: string; sats: number };
      for (const a of hubAccounts) if (a.login === login) a.balance_sat += sats;
    }
    if (target && cmd === "lndhub") {
      const url = target.lndhub && target.status === "running" ? "http://127.0.0.1:50062" : null;
      const public_url = publishedHubs.has(target) ? "https://hub.example.org" : null;
      const link = (login: string, at: string) =>
        `lndhub://${login}:${random(login, "0123456789abcdef", 20)}@${at}`;
      const accounts = hubAccounts.map((a) => ({
        ...a,
        link: link(a.login, url ?? ""),
        public_link: public_url && link(a.login, public_url),
      }));
      return { enabled: target.lndhub, url, public_url, error: null, accounts };
    }
    if (target && cmd === "set_lnc") target.lnc = (args as { on: boolean }).on;
    if (cmd === "lnc_sessions") return sessions;
    if (cmd === "revoke_lnc_session")
      sessions = sessions.map((s) =>
        s.id === (args as { id: string }).id
          ? { ...s, status: "revoked", phrase: null, ended_at: past(0) }
          : s,
      );
    if (cmd === "add_lnc_session") {
      const { label, access, days, mailbox } = (args as { session: NewLncSession }).session;
      const added = {
        ...session(`${sessions.length + 1}`, label, access, "waiting", past(0), days),
        mailbox: mailbox!,
      };
      sessions = [added, ...sessions];
      // An app uses the phrase after a while.
      setTimeout(
        () =>
          (sessions = sessions.map((s) =>
            s.id === added.id && s.status === "waiting"
              ? { ...s, status: "paired", phrase: null }
              : s,
          )),
        12_000,
      );
      return added;
    }
    if (cmd === "draft_template") {
      const template = templates.find((t) => t.id === (args as { template: string }).template)!;
      return {
        name: "draft",
        node: [spec("bitcoind", "bitcoind"), ...template.node.map((n) => spec(n.name, n.kind))],
      };
    }
    if (cmd === "draft")
      return {
        name: "draft",
        node: [
          spec("bitcoind", "bitcoind"),
          spec("alice", "lnd"),
          spec("bob", "lnd"),
          spec("carol", "cln"),
        ],
      };
    if (cmd === "draft_node") {
      const { kind, taken } = args as { kind: NodeKind; taken: string[] };
      return spec(
        ["alice", "bob", "carol", "dave", "erin", "frank"].find((n) => !taken.includes(n)) ??
          "grace",
        kind,
      );
    }
    if (cmd === "default_command") return commands[(args as { kind: NodeKind }).kind];
    if (cmd === "configure_node") {
      const { name, kind, version, command = "" } = (args as { node: NodeSpec }).node;
      const changed = nodes.find((n) => n.name === name);
      if (changed && version) changed.version = version;
      const missing = ["--noseedbackup", "--restlisten"].find((o) => !command.includes(o));
      if (kind === "lnd" && missing)
        throw `the command of ${name} needs \`${missing}\`, or Boltyard cannot use the node`;
      if (command === commands[kind]) changedCommands.delete(name);
      else changedCommands.set(name, command);
      return null;
    }
    if (cmd === "spec")
      return {
        name: "demo",
        node: nodes.map((n) => ({ ...spec(n.name, n.kind), version: n.version })),
      };
    if (cmd === "images")
      return [
        {
          kind: "bitcoind",
          repository: "bitcoin/bitcoin",
          version: "31.3",
          default_version: "31.3",
        },
        {
          kind: "lnd",
          repository: "lightninglabs/lnd",
          version: "v0.22.0-beta",
          default_version: "v0.22.0-beta",
        },
        {
          kind: "cln",
          repository: "elementsproject/lightningd",
          version: "v26.12.1",
          default_version: "v26.12.1",
        },
        {
          kind: "litd",
          repository: "lightninglabs/lightning-terminal",
          version: "v0.18.0",
          default_version: "v0.18.0",
        },
        {
          kind: "eclair",
          repository: "boltyard/eclair",
          version: "0.14.10",
          default_version: "0.14.10",
        },
      ];
    if (cmd === "available_versions")
      return ["daily-testing-only", "v0.22.0-beta", "v0.21.8-beta", "v0.20.8-beta", "v0.21.7-beta"];
    if (cmd === "check_for_updates") return "9.9.9";
    if (cmd === "connect_info") {
      const { node } = args as { node: string };
      return connectInfo(nodes.find((n) => n.name === node)!);
    }
    if (cmd === "save_keys")
      return `/Users/you/.boltyard/credentials/demo/${(args as { node: string }).node}`;
    if (cmd === "close_channel") {
      const { node, outpoint } = args as { node: string; outpoint: string };
      const closer = nodes.find((n) => n.name === node)!;
      await new Promise((done) => setTimeout(done, 1500));
      const gone = () => {
        for (const n of nodes)
          n.channels = n.channels.filter((c) => c.funding_outpoint !== outpoint);
      };
      const { force } = args as { force: boolean };
      if (!force) return (gone(), null);
      // The money of the node that closes by force stays locked for a while.
      closer.channels = closer.channels.map((c) =>
        c.funding_outpoint === outpoint ? { ...c, state: "closing" } : c,
      );
      setTimeout(gone, 8000);
      return null;
    }
    if (cmd === "open_channel") {
      // Long enough to see that it is on its way.
      await new Promise((done) => setTimeout(done, 3000));
      const { from, to, sats } = args as { from: string; to: string; sats: number };
      const channel = open(
        `new-${from}-${to}-${nodes.flatMap((n) => n.channels).length}`,
        nodes.find((n) => n.name === to)!.info!.alias,
        sats,
        sats,
      );
      nodes.find((n) => n.name === from)!.channels.push(channel);
      return channel;
    }
    if (cmd === "create_invoice") {
      const { node, sats, memo, hold } = args as HoldRequest;
      const bolt11 = `lnbcrt500u1p4jkmk${random("invoice", "qpzry9x8gf2tvdw0s3jn54khce6mua7l", 224)}`;
      const payment_hash = hex(`hold-${Date.now()}`, 64);
      if (hold) {
        const invoice = { node, bolt11, payment_hash, amount_msat: sats * 1000, memo };
        holds = [{ ...invoice, status: "waiting", can_settle: true }, ...holds];
        // Somebody pays it after a while.
        setTimeout(
          () =>
            (holds = holds.map((h) =>
              h.payment_hash === payment_hash ? { ...h, status: "held" } : h,
            )),
          6000,
        );
      }
      return { bolt11, payment_hash };
    }
    if (cmd === "open_terminal") {
      const { output } = args as { output: { onmessage: (chunk: Uint8Array) => void } };
      output.onmessage(
        new TextEncoder().encode(
          "\x1b[2mlncli is set up for this node. Try: lncli getinfo\x1b[0m\r\nalice $ ",
        ),
      );
    }
    return null;
  },
  { shouldMockEvents: true },
);

const publishedMints = new WeakSet<object>();
const publishedHubs = new WeakSet<object>();
const hubAccounts: { login: string; label: string; balance_sat: number }[] = [];
