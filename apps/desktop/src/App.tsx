import {
  ArrowUpRight,
  Cable,
  Camera,
  ChartColumn,
  Command as CommandIcon,
  Copy,
  CopyPlus,
  ExternalLink,
  FileInput,
  FileOutput,
  Globe,
  GlobeOff,
  History,
  Info,
  Pencil,
  Pickaxe,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  ScrollText,
  Settings2,
  Smartphone,
  Square,
  SquareTerminal,
  Trash2,
  Unplug,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import type { ImportPlan } from "./bindings/ImportPlan";
import type { NetworkSummary } from "./bindings/NetworkSummary";
import type { NodeKind } from "./bindings/NodeKind";
import type { NodeState } from "./bindings/NodeState";
import type { Route } from "./bindings/Route";
import {
  ActionDialog,
  type ActionName,
  actionNames,
  actions as nodeActions,
} from "./components/Actions";
import { AutoPayButton, AutoPayPanel, useAutoPay } from "./components/AutoPay";
import { AutoMine, intervals, useAutoMine } from "./components/AutoMine";
import { Canvas, type CanvasHandle, type Selection } from "./components/Canvas";
import { CloseChannelDialog, OpenChannelDialog, PayPeerDialog } from "./components/Channels";
import {
  AddNodeDialog,
  CreateDialog,
  DeleteDialog,
  RemoveNodeDialog,
  RenameNodeDialog,
} from "./components/Dialogs";
import { ChangelogDialog } from "./components/Changelog";
import { Dock, type DockTab, sameTab, statisticsTab } from "./components/Dock";
import {
  type ChannelAction,
  ChannelInspector,
  type InspectorTab,
  NodeInspector,
} from "./components/Inspector";
import { LncDialog } from "./components/Lnc";
import { Menu, type MenuItem } from "./components/Menu";
import { NodeTray } from "./components/NodeTray";
import { type Action, Palette } from "./components/Palette";
import { RouteBar } from "./components/Payments";
import { Quitting } from "./components/Quitting";
import { Settings } from "./components/Settings";
import { SnapshotsDialog, type SnapshotsView } from "./components/Snapshots";
import { Sidebar } from "./components/Sidebar";
import { FirstBuildNote, SetupBar } from "./components/Templates";
import { DuplicateDialog, ExportDialog, ImportDialog } from "./components/Transfer";
import { version } from "./changelog";
import {
  type Ends,
  type Link,
  links,
  type Position,
  isOpen,
  outsideLinks,
  withClosing,
} from "./graph";
import { useRestoredLayouts } from "./layout";
import { interval } from "./time";
import { themes, usePreferences } from "./preferences";
import {
  ChainContext,
  useAction,
  useCopy,
  useEngineEvents,
  useNetwork,
  useNetworks,
  useClosing,
  useOpening,
  usePayments,
  usePower,
  useRefresh,
  useStored,
} from "./store";
import { Button, IconButton, kinds, ResizeHandle, sats, Toolbar } from "./ui";

export function App() {
  useEngineEvents();
  const networks = useNetworks();
  const [picked, setPicked] = useStored<string | null>("network", null);
  const [{ sidebar, mineBlocks }, update] = usePreferences();
  const [settings, setSettings] = useState(false);
  const [changelog, setChangelog] = useState(false);
  /** The version that ran last, so that an update can show what changed. */
  const [lastVersion, setLastVersion] = useStored<string | null>("version", null);
  const [creating, setCreating] = useState<{ source?: string }>();
  const [deleting, setDeleting] = useState<string>();
  const [snapshots, setSnapshots] = useState<{ network: string; initial: SnapshotsView }>();
  const [exporting, setExporting] = useState<string>();
  const [importing, setImporting] = useState<ImportPlan>();
  const [duplicating, setDuplicating] = useState<string>();
  const { run: pickImport } = useAction(api.pickImport);
  const startImport = () => pickImport([], (plan) => setImporting(plan ?? undefined));
  const [menu, setMenu] = useState<{ network: string; at: Position }>();
  const power = usePower();
  const refresh = useRefresh();
  const { run: runRefresh } = refresh;
  const mine = useAction(
    (n: string, blocks: number) =>
      api.mine(n, blocks).then((height) => `Mined ${n} to height ${height}`),
    (text) => text,
  );
  const [palette, setPalette] = useState(false);
  const [actions, setActions] = useState<Action[]>([]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.shiftKey || e.altKey) return;
      const shortcuts: Record<string, () => void> = {
        k: () => setPalette((open) => !open),
        b: () => update({ sidebar: !sidebar }),
        r: () => runRefresh(),
        ",": () => setSettings((open) => !open),
      };
      const shortcut = shortcuts[e.key.toLowerCase()];
      // On other systems Ctrl belongs to the shell while a terminal has focus.
      if (!shortcut || (e.ctrlKey && (e.target as Element).closest?.(".xterm"))) return;
      e.preventDefault();
      shortcut();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [sidebar, update, runRefresh]);

  useEffect(() => {
    if (lastVersion === version) return;
    // Not on the very first launch, when nothing is new compared to before.
    if (lastVersion) setChangelog(true);
    setLastVersion(version);
  }, [lastVersion, setLastVersion]);

  const all = networks.data ?? [];
  const current = all.find((n) => n.name === picked) ?? all[0];
  const goTo = (name: string) => {
    setPicked(name);
    setSettings(false);
  };
  const globalActions: Action[] = [
    { group: "Networks", label: "New network", run: () => setCreating({}) },
    { group: "Networks", label: "Import network", run: startImport },
    ...all.map((n) => ({ group: "Networks", label: `Go to ${n.name}`, run: () => goTo(n.name) })),
    { group: "Application", label: "Refresh", run: () => runRefresh() },
    { group: "Application", label: "Settings", run: () => setSettings(true) },
    { group: "Application", label: "What's new", run: () => setChangelog(true) },
    ...themes.map((t) => ({
      group: "Application",
      label: `Use ${t} theme`,
      run: () => update({ theme: t }),
    })),
    {
      group: "Application",
      label: sidebar ? "Hide sidebar" : "Show sidebar",
      run: () => update({ sidebar: !sidebar }),
    },
  ];

  const menuNetwork = all.find((n) => n.name === menu?.network);
  const menuGroups = ({ name, running, chain }: NetworkSummary): MenuItem[][] => {
    const busy = !!power.change(name);
    const regtest = chain === "regtest";
    return [
      busy
        ? []
        : running
          ? [
              ...(regtest ? [mineItem(mineBlocks, (blocks) => mine.run([name, blocks]))] : []),
              { label: "Restart", icon: RotateCw, run: () => power.restart.run([name]) },
              { label: "Stop", icon: Square, tone: "danger", run: () => power.down.run([name]) },
            ]
          : [{ label: "Start", icon: Play, tone: "ok", run: () => power.up.run([name]) }],
      // A saved channel state is out of date on a chain that goes on, and using it loses money.
      !regtest
        ? []
        : [
            ...(busy
              ? []
              : [
                  {
                    label: "Save snapshot…",
                    icon: Camera,
                    run: () => setSnapshots({ network: name, initial: "save" }),
                  },
                ]),
            {
              label: "Snapshots…",
              icon: History,
              run: () => setSnapshots({ network: name, initial: "list" }),
            },
          ],
      busy || !regtest
        ? []
        : [
            { label: "Duplicate…", icon: CopyPlus, run: () => setDuplicating(name) },
            { label: "Export…", icon: FileOutput, run: () => setExporting(name) },
          ],
      busy ? [] : [{ label: "Delete…", icon: Trash2, danger: true, run: () => setDeleting(name) }],
    ];
  };

  return (
    <div className="flex h-full">
      <Quitting />
      <Sidebar
        networks={all}
        selected={current?.name}
        settings={settings}
        menu={menu?.network}
        change={power.change}
        onSelect={goTo}
        onMenu={(network, at) =>
          !all.find((n) => n.name === network)?.error && setMenu({ network, at })
        }
        onCreate={() => setCreating({})}
        onImport={startImport}
        onSettings={() => setSettings(true)}
        onChangelog={() => setChangelog(true)}
      />
      {settings && <Settings />}
      {/* Hidden rather than removed behind the settings, so open terminals keep running. */}
      <div className={settings ? "hidden" : "contents"}>
        {networks.error && !networks.data ? (
          <Message title="Can't reach Docker" detail={String(networks.error)}>
            <Button variant="primary" busy={networks.isFetching} onClick={() => networks.refetch()}>
              Try again
            </Button>
          </Message>
        ) : current?.error ? (
          <Message title={`Can't read ${current.name}`} detail={current.error}>
            <Button variant="primary" busy={networks.isFetching} onClick={() => networks.refetch()}>
              Try again
            </Button>
          </Message>
        ) : current ? (
          // One failed refresh keeps it, because removing it would end every open terminal.
          <Workspace
            key={current.name}
            name={current.name}
            offline={
              networks.error
                ? `Can't reach Docker, so this may be out of date. ${networks.error}`
                : undefined
            }
            onActions={setActions}
            refresh={refresh}
            onPalette={() => setPalette(true)}
            onDelete={setDeleting}
            onSnapshots={setSnapshots}
            onExport={setExporting}
            onDuplicate={setDuplicating}
          />
        ) : networks.isPending ? (
          <main className="flex-1">
            <Toolbar title="" />
          </main>
        ) : (
          <Message
            title="Create your first network"
            detail="Bitcoin Core and Lightning nodes, running locally and ready to pay each other in seconds."
          >
            <div className="flex gap-2">
              <Button variant="primary" icon={Plus} onClick={() => setCreating({})}>
                New network
              </Button>
              <Button
                icon={FileInput}
                title="From an export of Boltyard or Polar"
                onClick={startImport}
              >
                Import network
              </Button>
            </div>
          </Message>
        )}
      </div>
      {palette && (
        <Palette
          actions={[...(current && !settings ? actions : []), ...globalActions]}
          onClose={() => setPalette(false)}
        />
      )}
      {creating && (
        <CreateDialog
          {...creating}
          taken={all.map((n) => n.name)}
          onClose={() => setCreating(undefined)}
          onCreated={(name, channels) => {
            goTo(name);
            setCreating(undefined);
            if (channels) power.build.run([name, channels]);
          }}
        />
      )}
      {importing && (
        <ImportDialog
          plan={importing}
          taken={all.map((n) => n.name)}
          onClose={() => setImporting(undefined)}
          onImported={(name) => {
            goTo(name);
            setImporting(undefined);
          }}
        />
      )}
      {exporting && <ExportDialog network={exporting} onClose={() => setExporting(undefined)} />}
      {duplicating && (
        <DuplicateDialog
          network={duplicating}
          taken={all.map((n) => n.name)}
          onClose={() => setDuplicating(undefined)}
          onNodesOnly={() => {
            setCreating({ source: duplicating });
            setDuplicating(undefined);
          }}
        />
      )}
      {changelog && <ChangelogDialog onClose={() => setChangelog(false)} />}
      {deleting && (
        <DeleteDialog
          network={deleting}
          chain={all.find((n) => n.name === deleting)?.chain}
          onClose={() => setDeleting(undefined)}
        />
      )}
      {snapshots && <SnapshotsDialog {...snapshots} onClose={() => setSnapshots(undefined)} />}
      {menu && menuNetwork && (
        <Menu
          label={menu.network}
          at={menu.at}
          groups={menuGroups(menuNetwork)}
          onClose={() => setMenu(undefined)}
        />
      )}
    </div>
  );
}

const mineItem = (blocks: number, run: (blocks: number) => void): MenuItem => ({
  label: blocks <= 1 ? "Mine block" : `Mine ${sats(blocks)} blocks`,
  icon: Pickaxe,
  tone: "bitcoin",
  run: () => run(blocks || 1),
});

function Message({
  title,
  detail,
  children,
}: {
  title: string;
  detail: string;
  children: React.ReactNode;
}) {
  return (
    <main className="flex flex-1 flex-col">
      <Toolbar title="" />
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center">
        <h2 className="text-[17px] font-semibold">{title}</h2>
        <p className="max-w-96 text-muted select-text">{detail}</p>
        {children}
      </div>
    </main>
  );
}

interface WorkspaceProps {
  name: string;
  /** Why nothing can be refreshed right now. */
  offline?: string;
  refresh: ReturnType<typeof useRefresh>;
  onActions: (actions: Action[]) => void;
  onPalette: () => void;
  onDelete: (network: string) => void;
  onSnapshots: (open: { network: string; initial: SnapshotsView }) => void;
  onExport: (network: string) => void;
  onDuplicate: (network: string) => void;
}

function Workspace({
  name,
  offline,
  refresh,
  onActions,
  onPalette,
  onDelete,
  onSnapshots,
  onExport,
  onDuplicate,
}: WorkspaceProps) {
  const { data: network, error } = useNetwork(name);
  const problem = offline ?? (network || !error ? undefined : String(error));
  const [selection, setSelection] = useState<Selection>();
  const [connecting, setConnecting] = useState<{ from: string; to: string; ends?: Ends }>();
  const [channelDialog, setChannelDialog] = useState<{ type: ChannelAction; link: Link }>();
  const allOpening = useOpening(name);
  const closing = useClosing(name);
  const [{ mineBlocks, panelWidth }, update] = usePreferences();
  const [tray, setTray] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [adding, setAdding] = useState<NodeKind>();
  const canvas = useRef<CanvasHandle>(null);
  const planning = useRef<Promise<unknown>>(Promise.resolve());
  const [dock, setDock] = useState<{ tabs: DockTab[]; active?: DockTab }>({ tabs: [] });
  // Kept across nodes, so comparing one tab between several nodes takes one click each.
  const [tab, setTab] = useStored<InspectorTab>("inspector", "info");
  /** The payment whose route the canvas shows. */
  const [shown, setShown] = useState<string>();
  const [menu, setMenu] = useState<{ target: Selection; at: Position }>();
  const openMenu = useCallback((target: Selection, at: Position) => setMenu({ target, at }), []);
  const [dialog, setDialog] = useState<{
    type: ActionName | "rename" | "remove" | "lnc";
    node: string;
  }>();
  const startNode = useAction(
    (n: string) => api.startNode(name, n).then(() => n),
    (n) => `${n} started`,
  );
  const stopNode = useAction(
    (n: string) => api.stopNode(name, n).then(() => n),
    (n) => `${n} stopped`,
  );
  const restartNode = useAction(
    (n: string) => api.restartNode(name, n).then(() => n),
    (n) => `${n} restarted`,
  );
  const openWeb = useAction(api.openWeb);
  const openTunnel = useAction(api.openTunnel);
  const closeTunnel = useAction(api.closeTunnel);
  const { up, down, change } = usePower();
  const copy = useCopy();
  const mine = useAction(api.mine, (height) => `Mined to height ${height}`);
  const autoMine = useAutoMine();
  const mineEvery = network?.mine_every ?? null;
  const autoPay = useAutoPay();
  const autoPaying = !!network?.payments;
  /** Whether the panel shows automatic payments, instead of what is selected. */
  const [paying, setPaying] = useState(false);
  const select = useCallback((target?: Selection) => {
    setSelection(target);
    if (target) setPaying(false);
  }, []);
  const chain = network?.chain ?? "regtest";
  const regtest = chain === "regtest";

  const nodes = network?.nodes ?? [];
  const running = nodes.some((n) => n.status !== "stopped");
  const dropped = useAction(
    async (kind: NodeKind, screen: Position) => {
      const center = canvas.current?.locate(screen);
      // One at a time, because each name depends on the nodes added before it.
      const added = planning.current.then(async () => {
        const spec = await api.spec(name);
        const node = await api.draftNode(
          kind,
          spec.node.map((n) => n.name),
        );
        if (center) canvas.current?.reserve(node.name, center);
        await api.addNode(name, node);
        return node.name;
      });
      planning.current = added.catch(() => {});
      const node = await added;
      if (running) await api.startNode(name, node);
      return node;
    },
    (node) => `${node} added`,
  );
  const changing = change(name);
  const busy = !!changing;
  const layouts = useRestoredLayouts();
  // The canvas has no place for nodes elsewhere.
  const opening = useMemo(
    () => (regtest ? allOpening : allOpening.filter((o) => !o.to.includes("@"))),
    [allOpening, regtest],
  );
  const node = selection?.type === "node" ? nodes.find((n) => n.name === selection.id) : undefined;
  const allLinks = network ? withClosing(links(network), closing) : [];
  const link =
    selection?.type === "channel" ? allLinks.find((l) => l.id === selection.id) : undefined;
  const { data: payments } = usePayments(
    name,
    running && (!!shown || !!link || (!!node && tab === "payments")),
  );
  const route = running ? payments?.find((p) => p.payment_hash === shown) : undefined;
  const routes = { payments, route, onRoute: (r?: Route) => setShown(r?.payment_hash) };
  const height = regtest
    ? nodes.find((n) => n.kind === "bitcoind")?.block_height
    : Math.max(0, ...nodes.flatMap((n) => (n.status === "running" ? (n.block_height ?? []) : [])));
  const openDock = (type: DockTab["type"], node: string) => {
    const tab = { type, node };
    setDock(({ tabs }) => ({
      tabs: tabs.some((t) => sameTab(t, tab)) ? tabs : [...tabs, tab],
      active: tab,
    }));
  };
  const closeDock = (tab: DockTab) =>
    setDock(({ tabs, active }) => {
      const rest = tabs.filter((t) => !sameTab(t, tab));
      return { tabs: rest, active: sameTab(tab, active) ? rest.at(-1) : active };
    });
  const showsStatistics = !!dock.active && sameTab(dock.active, statisticsTab);
  const peersOf = (node: string) =>
    nodes.filter((n) => n.kind !== "bitcoind" && n.name !== node).map((n) => n.name);

  const isRunning = (node: string) => nodes.some((n) => n.name === node && n.status === "running");
  const canPay = ({ from, to, channel }: Link) =>
    channel.state === "active" && isRunning(from) && isRunning(to);
  const canClose = ({ from, channel }: Link) =>
    isOpen(channel) && !!channel.funding_outpoint && isRunning(from);
  const channelMenu = (link: Link): MenuItem[][] => [
    canPay(link)
      ? [
          {
            label: "Send payment…",
            icon: ArrowUpRight,
            run: () => setChannelDialog({ type: "pay", link }),
          },
        ]
      : [],
    [
      {
        label: "Show details",
        icon: Info,
        run: () => select({ type: "channel", id: link.id }),
      },
      ...(link.channel.funding_outpoint
        ? [
            {
              label: "Copy funding output",
              icon: Copy,
              run: () => copy("Funding output", link.channel.funding_outpoint!),
            },
          ]
        : []),
      ...(isRunning(link.from) && isRunning(link.to)
        ? [
            {
              label: "Open another channel…",
              icon: Cable,
              run: () => setConnecting({ from: link.from, to: link.to }),
            },
          ]
        : []),
    ],
    canClose(link)
      ? [
          {
            label: "Close channel…",
            icon: Unplug,
            danger: true,
            run: () => setChannelDialog({ type: "close", link }),
          },
        ]
      : [],
  ];
  const menuNode =
    menu?.target.type === "node" ? nodes.find((n) => n.name === menu.target.id) : undefined;
  const menuLink =
    menu?.target.type === "channel" ? allLinks.find((l) => l.id === menu.target.id) : undefined;
  const menuGroups = ({
    name: node,
    kind,
    status,
    tunnel,
    lnc,
    web,
    capabilities,
  }: NodeState): MenuItem[][] => {
    const on = status !== "stopped";
    const lightning = kind !== "bitcoind";
    const show = (tab: InspectorTab) => {
      setTab(tab);
      select({ type: "node", id: node });
    };
    return [
      status !== "running"
        ? []
        : lightning
          ? actionNames.map((type) => ({
              label: `${type}…`,
              icon: nodeActions[type].icon,
              run: () => setDialog({ type, node }),
            }))
          : [mineItem(mineBlocks, (blocks) => mine.run([name, blocks]))],
      [
        ...(on
          ? [
              {
                label: "Open terminal",
                icon: SquareTerminal,
                run: () => openDock("terminal", node),
              },
            ]
          : []),
        ...(web
          ? [
              {
                label: `Open ${kinds[kind].label}`,
                icon: ExternalLink,
                run: () => openWeb.run([name, node]),
              },
            ]
          : []),
        ...(status === "running" && capabilities?.remote_port
          ? [
              tunnel
                ? {
                    label: "Close tunnel",
                    icon: GlobeOff,
                    run: () => closeTunnel.run([name, node]),
                  }
                : {
                    label: "Open tunnel",
                    icon: Globe,
                    run: () => {
                      show("connect");
                      openTunnel.run([name, node]);
                    },
                  },
            ]
          : []),
        ...(status === "running" && lnc
          ? [
              {
                label: "App sessions…",
                icon: Smartphone,
                run: () => setDialog({ type: "lnc", node }),
              },
            ]
          : []),
        { label: "Show logs", icon: ScrollText, run: () => openDock("logs", node) },
        { label: "Configure", icon: Settings2, run: () => show("config") },
      ],
      on
        ? [
            { label: "Restart", icon: RotateCw, run: () => restartNode.run([node]) },
            { label: "Stop", icon: Square, tone: "danger", run: () => stopNode.run([node]) },
          ]
        : [{ label: "Start", icon: Play, tone: "ok", run: () => startNode.run([node]) }],
      lightning
        ? [
            { label: "Rename…", icon: Pencil, run: () => setDialog({ type: "rename", node }) },
            {
              label: "Remove…",
              icon: Trash2,
              danger: true,
              run: () => setDialog({ type: "remove", node }),
            },
          ]
        : [],
    ];
  };
  const payers = nodes.filter((n) => n.kind !== "bitcoind").map((n) => n.name);
  const canAutoPay = running && regtest && payers.length > 1;
  const showPaying = paying && canAutoPay;
  const nodeNames = nodes.map((n) => n.name).join(" ");

  useEffect(() => {
    onActions([
      running
        ? { group: name, label: "Stop network", run: () => down.run([name]) }
        : { group: name, label: "Start network", run: () => up.run([name]) },
      ...(running && regtest
        ? [1, 6, 100].map((n) => ({
            group: name,
            label: `Mine ${n} block${n > 1 ? "s" : ""}`,
            run: () => mine.run([name, n]),
          }))
        : []),
      ...(running && regtest
        ? intervals
            .filter((seconds) => seconds !== mineEvery)
            .map((seconds) => ({
              group: name,
              label: `Mine a block every ${interval(seconds)}`,
              run: () => autoMine.run([name, seconds]),
            }))
        : []),
      ...(running && mineEvery
        ? [
            {
              group: name,
              label: "Stop mining automatically",
              run: () => autoMine.run([name, null]),
            },
          ]
        : []),
      {
        group: name,
        label: "Show statistics",
        run: () => openDock(statisticsTab.type, statisticsTab.node),
      },
      ...(canAutoPay
        ? [{ group: name, label: "Automatic payments", run: () => setPaying(true) }]
        : []),
      ...(running && autoPaying
        ? [
            {
              group: name,
              label: "Stop automatic payments",
              run: () => autoPay.run([name, null]),
            },
          ]
        : []),
      ...nodeNames
        .split(" ")
        .filter(Boolean)
        .flatMap((n) => [
          { group: name, label: `Inspect ${n}`, run: () => select({ type: "node", id: n }) },
          { group: name, label: `Logs of ${n}`, run: () => openDock("logs", n) },
          ...(running
            ? [{ group: name, label: `Terminal in ${n}`, run: () => openDock("terminal", n) }]
            : []),
        ]),
      { group: name, label: "Add node", run: () => setTray(true) },
      ...(regtest
        ? [
            {
              group: name,
              label: "Save snapshot",
              run: () => onSnapshots({ network: name, initial: "save" }),
            },
            {
              group: name,
              label: "Snapshots",
              run: () => onSnapshots({ network: name, initial: "list" }),
            },
            { group: name, label: "Duplicate network", run: () => onDuplicate(name) },
            { group: name, label: "Export network", run: () => onExport(name) },
          ]
        : []),
      { group: name, label: "Delete network", run: () => onDelete(name) },
    ]);
  }, [
    name,
    running,
    regtest,
    nodeNames,
    mineEvery,
    canAutoPay,
    autoPaying,
    autoPay,
    select,
    onActions,
    onDelete,
    onSnapshots,
    onExport,
    onDuplicate,
    up,
    down,
    mine,
    autoMine,
  ]);

  return (
    <ChainContext value={chain}>
      <main className="flex min-w-0 flex-1 flex-col">
        <Toolbar
          title={name}
          detail={
            changing
              ? changing[0]!.toUpperCase() + changing.slice(1)
              : running
                ? height
                  ? `${regtest ? "" : "Mutinynet · "}Block ${sats(height)}`
                  : "Starting"
                : "Stopped"
          }
        >
          <Button
            icon={Plus}
            aria-expanded={tray}
            className="aria-expanded:bg-hover"
            disabled={busy}
            onClick={() => setTray(!tray)}
          >
            Add node
          </Button>
          {running && regtest && (
            <div className="flex">
              <Button
                icon={Pickaxe}
                tone="bitcoin"
                busy={mine.pending}
                disabled={busy}
                className="rounded-r-none"
                onClick={() => mine.run([name, mineBlocks || 1])}
              >
                Mine {mineBlocks <= 1 ? "block" : `${sats(mineBlocks)} blocks`}
              </Button>
              <AutoMine
                network={name}
                every={mineEvery}
                next={network?.next_block_at ?? null}
                disabled={busy}
              />
            </div>
          )}
          {canAutoPay && (
            <AutoPayButton
              payments={network?.payments ?? null}
              tally={network?.payment_tally ?? null}
              open={paying}
              disabled={busy}
              onClick={() => setPaying(!paying)}
            />
          )}
          {changing && !["starting", "stopping", "restarting"].includes(changing) ? (
            <Button busy className="capitalize">
              {changing}
            </Button>
          ) : changing === "stopping" || (running && !busy) ? (
            <Button icon={Square} tone="danger" busy={busy} onClick={() => down.run([name])}>
              Stop
            </Button>
          ) : (
            <Button icon={Play} tone="ok" busy={busy} onClick={() => up.run([name])}>
              Start
            </Button>
          )}
          <span aria-hidden className="mx-1 h-5 w-px bg-line" />
          <IconButton
            icon={ChartColumn}
            label="Statistics"
            aria-pressed={showsStatistics}
            className="aria-pressed:bg-hover aria-pressed:text-text"
            onClick={() =>
              showsStatistics
                ? closeDock(statisticsTab)
                : openDock(statisticsTab.type, statisticsTab.node)
            }
          />
          <IconButton
            icon={RefreshCw}
            label="Refresh (⌘R)"
            aria-busy={refresh.pending}
            className={refresh.pending ? "[&>svg]:animate-spin" : ""}
            onClick={() => refresh.run()}
          />
          <IconButton
            icon={CommandIcon}
            label="Commands (⌘K)"
            // Leaves room for the name of the network. The keys always work.
            className="max-[1000px]:hidden"
            onClick={onPalette}
          />
          <IconButton
            icon={Trash2}
            label="Delete network"
            disabled={busy}
            onClick={() => onDelete(name)}
          />
        </Toolbar>
        {problem && (
          <p
            role="status"
            className="shrink-0 border-b border-line px-4 py-2 break-words text-warn select-text"
          >
            {problem}
          </p>
        )}
        <NodeTray
          chain={chain}
          open={tray}
          onHover={setHovered}
          onDrop={(kind, at) => dropped.run([kind, at])}
          onPick={setAdding}
          onClose={() => setTray(false)}
        />
        <div className="flex min-h-0 flex-1">
          <div
            className={`relative min-w-0 flex-1 ${hovered ? "after:pointer-events-none after:absolute after:inset-0 after:z-10 after:border-2 after:border-accent after:bg-accent/5" : ""}`}
          >
            {changing === "building" && <SetupBar network={name} />}
            {!regtest && changing === "starting" && <FirstBuildNote />}
            {route && <RouteBar route={route} onClose={() => setShown(undefined)} />}
            {network && (
              <Canvas
                key={layouts}
                ref={canvas}
                network={network}
                selection={selection}
                route={route}
                onSelect={select}
                opening={opening}
                closing={closing}
                onConnect={(from, to, ends) => setConnecting({ from, to, ends })}
                onMenu={openMenu}
              />
            )}
          </div>
          {(showPaying || node || link) && (
            <aside
              aria-label="Inspector"
              style={{ width: panelWidth }}
              className="@container relative flex shrink-0 flex-col border-l border-line bg-surface"
            >
              <ResizeHandle
                label="Resize panel"
                edge="left"
                size={panelWidth}
                min={300}
                max={720}
                onResize={(size) => update({ panelWidth: size })}
              />
              {showPaying && (
                <AutoPayPanel
                  network={name}
                  nodes={payers}
                  payments={network?.payments ?? null}
                  tally={network?.payment_tally ?? null}
                  onClose={() => setPaying(false)}
                />
              )}
              {!showPaying && node && (
                <NodeInspector
                  key={node.name}
                  network={name}
                  node={node}
                  peers={peersOf(node.name)}
                  tab={tab}
                  onTab={setTab}
                  links={allLinks.filter((l) => l.from === node.name || l.to === node.name)}
                  outside={network ? outsideLinks(network, node.name) : []}
                  onCloseChannel={(link) => setChannelDialog({ type: "close", link })}
                  onChannel={(id) => select({ type: "channel", id })}
                  onPaid={setShown}
                  {...routes}
                  onDock={openDock}
                  onClose={() => setSelection(undefined)}
                />
              )}
              {!showPaying && link && (
                <ChannelInspector
                  link={link}
                  payable={canPay(link)}
                  closable={canClose(link)}
                  onAct={(type) => setChannelDialog({ type, link })}
                  {...routes}
                  onClose={() => setSelection(undefined)}
                />
              )}
            </aside>
          )}
        </div>
        {dock.tabs.length > 0 && (
          <Dock
            network={name}
            nodes={nodes}
            {...dock}
            onActivate={(active) => setDock((d) => ({ ...d, active }))}
            onClose={closeDock}
          />
        )}
        {connecting && (
          <OpenChannelDialog
            network={name}
            nodes={nodes}
            from={connecting.from}
            to={connecting.to}
            ends={connecting.ends}
            onClose={() => setConnecting(undefined)}
          />
        )}
        {channelDialog?.type === "pay" && (
          <PayPeerDialog
            network={name}
            link={channelDialog.link}
            onPaid={setShown}
            onClose={() => setChannelDialog(undefined)}
          />
        )}
        {channelDialog?.type === "close" && (
          <CloseChannelDialog
            network={name}
            link={channelDialog.link}
            onClose={() => setChannelDialog(undefined)}
          />
        )}
        {adding && (
          <AddNodeDialog
            network={name}
            chain={chain}
            initial={adding}
            running={running}
            onClose={() => setAdding(undefined)}
            onAdded={(node) => {
              setAdding(undefined);
              select({ type: "node", id: node });
            }}
          />
        )}
        {menu && (menuNode || menuLink) && (
          <Menu
            label={menuNode?.name ?? `Channel ${menuLink!.from} → ${menuLink!.to}`}
            at={menu.at}
            groups={menuNode ? menuGroups(menuNode) : channelMenu(menuLink!)}
            onClose={() => setMenu(undefined)}
          />
        )}
        {dialog?.type === "lnc" ? (
          <LncDialog
            network={name}
            node={dialog.node}
            builtIn={nodes.find((n) => n.name === dialog.node)?.capabilities?.lnc_built_in}
            onClose={() => setDialog(undefined)}
          />
        ) : dialog?.type === "remove" ? (
          <RemoveNodeDialog
            network={name}
            node={dialog.node}
            onClose={() => setDialog(undefined)}
          />
        ) : dialog?.type === "rename" ? (
          <RenameNodeDialog
            network={name}
            node={dialog.node}
            running={nodes.some((n) => n.name === dialog.node && n.status !== "stopped")}
            taken={nodes.map((n) => n.name)}
            onClose={() => setDialog(undefined)}
            onRename={(to) => canvas.current?.follow(dialog.node, to)}
            onRenamed={(to) => {
              canvas.current?.forget(dialog.node);
              // Its terminals ended with the old container.
              setDock(({ tabs, active }) => {
                const rest = tabs.filter((t) => t.node !== dialog.node);
                return { tabs: rest, active: active?.node === dialog.node ? rest.at(-1) : active };
              });
              setSelection((s) =>
                s?.type === "node" && s.id === dialog.node ? { type: "node", id: to } : s,
              );
            }}
          />
        ) : (
          dialog && (
            <ActionDialog
              key={dialog.type}
              action={dialog.type}
              network={name}
              node={dialog.node}
              peers={peersOf(dialog.node)}
              holds={
                !!network?.nodes.find((n) => n.name === dialog.node)?.capabilities?.hold_invoices
              }
              onPaid={setShown}
              onClose={() => setDialog(undefined)}
            />
          )
        )}
      </main>
    </ChainContext>
  );
}
