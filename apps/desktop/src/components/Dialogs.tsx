import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Plus, X } from "lucide-react";
import { useEffect, useState } from "react";
import { api } from "../api";
import type { NodeKind } from "../bindings/NodeKind";
import type { NodeSpec } from "../bindings/NodeSpec";
import type { PlannedChannel } from "../bindings/PlannedChannel";
import type { Template } from "../bindings/Template";
import { templatePositions } from "../graph";
import { forgetLayout, placeNodes } from "../layout";
import { neededBitcoind } from "../bitcoind";
import { useAction, useImages, useSnapshots, useSpec, useToast } from "../store";
import {
  Button,
  Dialog,
  firstFree,
  FormDialog,
  IconButton,
  invalid,
  KindMark,
  kinds,
  NAME,
  NameField,
  offered,
  Segmented,
} from "../ui";
import { TemplateCards } from "./Templates";
import { VersionDialog } from "./VersionDialog";

interface CreateProps {
  taken: string[];
  /** A network to copy the nodes and their settings from. */
  source?: string;
  onClose: () => void;
  /** With the channels to open, if the network comes from a template. */
  onCreated: (name: string, channels?: PlannedChannel[]) => void;
}

/** Asks what to start from, then for the details. */
export function CreateDialog(props: CreateProps) {
  const [start, setStart] = useState<Template | "empty">();
  if (!start && !props.source)
    return (
      <Dialog title="New network" size="large" onClose={props.onClose}>
        <TemplateCards onPick={setStart} />
      </Dialog>
    );
  return (
    <PlanDialog
      {...props}
      template={start === "empty" ? undefined : start}
      onBack={start && (() => setStart(undefined))}
    />
  );
}

/** A node of the new network, and its name in the template, which stays when it is renamed. */
type Planned = NodeSpec & { origin?: string };

function PlanDialog({
  taken,
  source,
  template,
  onBack,
  onClose,
  onCreated,
}: CreateProps & { template?: Template; onBack?: () => void }) {
  const [name, setName] = useState(() =>
    template && !taken.includes(template.id)
      ? template.id
      : firstFree(template?.id ?? "network", taken),
  );
  const [nodes, setNodes] = useState<Planned[]>([]);
  const [picking, setPicking] = useState<number>();
  const toast = useToast();
  const create = useAction(api.create);
  // The engine plans the network, so the app and the CLI name and version nodes the same way.
  const draft = useQuery({
    queryKey: ["draft", source, template?.id],
    queryFn: () =>
      source
        ? api.spec(source)
        : template
          ? api.draftTemplate("draft", template.id)
          : api.draft("draft", [
              ["lnd", 2],
              ["cln", 1],
            ]),
    gcTime: 0,
    staleTime: Number.POSITIVE_INFINITY,
  });
  useEffect(() => {
    if (draft.data) setNodes(draft.data.node.map((n) => ({ ...n, origin: template && n.name })));
  }, [draft.data, template]);

  const names = nodes.map((n) => n.name);
  const update = (index: number, changes: Partial<NodeSpec>) =>
    setNodes((all) => all.map((n, i) => (i === index ? { ...n, ...changes } : n)));
  const images = useImages();
  const bitcoind = neededBitcoind(
    nodes.map((n) => n.kind),
    nodes,
    images.data,
  );
  const add = (kind: NodeKind) =>
    api.draftNode(kind, names).then(
      (node) =>
        setNodes((all) => {
          // Nothing exists yet that a newer Bitcoin Core could change.
          const version = neededBitcoind([kind], all, images.data);
          const chain = all.map((n) => (version && n.kind === "bitcoind" ? { ...n, version } : n));
          return [...chain, node];
        }),
      (e) => toast(String(e), true),
    );
  const picked = picking === undefined ? undefined : nodes[picking];

  const renamed = new Map(nodes.flatMap((n) => (n.origin ? [[n.origin, n.name] as const] : [])));
  /** Those whose nodes are both still there. */
  const channels = template?.channel.flatMap((c) => {
    const from = renamed.get(c.from);
    const to = renamed.get(c.to);
    return from && to ? [{ ...c, from, to }] : [];
  });
  const submit = () =>
    create.run([{ name, node: nodes.map(({ origin: _, ...node }) => node) }], () => {
      const added = nodes.filter((n) => !n.origin).map((n) => n.name);
      if (template) placeNodes(name, templatePositions(template, renamed, added));
      onCreated(name, channels);
    });

  return (
    <>
      <FormDialog
        title={source ? `Duplicate ${source}` : (template?.title ?? "Empty network")}
        size="medium"
        leading={onBack && <IconButton icon={ArrowLeft} label="Back" onClick={onBack} />}
        submit="Create network"
        busy={create.pending}
        disabled={!nodes.length || !!bitcoind}
        onClose={onClose}
        onSubmit={submit}
      >
        <NameField
          problem={taken.includes(name) ? "Another network has this name" : undefined}
          value={name}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setName(e.target.value)}
        />
        {source && (
          <p className="-mt-2 text-muted">
            Copies the nodes and their settings. Wallets and channels start empty.
          </p>
        )}
        {channels && (
          <p className="-mt-2 text-muted">
            {channels.length
              ? `Starts right away with money in every node and ${channels.length} open channel${channels.length > 1 ? "s" : ""}.`
              : "Starts right away with money in every node, but no channels, because their nodes are removed."}
          </p>
        )}
        <div className="flex flex-col gap-1.5">
          <span className="text-muted">Nodes</span>
          <ul className="max-h-80 divide-y divide-line overflow-y-auto rounded-lg border border-line">
            {nodes.map((node, i) => (
              // Rows are only appended or removed, and names change while typing, so the index is the key.
              <li key={i} className="flex h-11 items-center gap-2 pr-1.5 pl-3">
                <span className="w-10">
                  <KindMark kind={node.kind} />
                </span>
                <input
                  ref={invalid(
                    names.indexOf(node.name) !== i ? "Another node has this name" : undefined,
                  )}
                  aria-label={`Name of node ${i + 1}`}
                  {...NAME}
                  autoComplete="off"
                  spellCheck={false}
                  value={node.name}
                  onChange={(e) => update(i, { name: e.target.value })}
                  className="h-8 min-w-0 flex-1 rounded-md border border-transparent bg-transparent px-2 font-medium select-text hover:border-line-strong focus:border-accent focus:outline-none invalid:border-danger"
                />
                <Button
                  variant="ghost"
                  aria-label={`Change version of ${node.name} from ${node.version}`}
                  className="font-mono text-[12px]"
                  onClick={() => setPicking(i)}
                >
                  {node.version}
                </Button>
                <IconButton
                  icon={X}
                  label={`Remove ${node.name}`}
                  disabled={node.kind === "bitcoind"}
                  onClick={() => setNodes((all) => all.filter((_, j) => j !== i))}
                />
              </li>
            ))}
          </ul>
          {bitcoind && (
            <p role="alert" className="text-danger">
              Eclair needs Bitcoin Core {bitcoind.split(".")[0]} or newer.
            </p>
          )}
        </div>
        <div className="flex gap-2">
          {offered.map((kind) => (
            <Button key={kind} icon={Plus} onClick={() => add(kind)}>
              {kinds[kind].label}
            </Button>
          ))}
        </div>
      </FormDialog>
      {picked && (
        <VersionDialog
          kind={picked.kind}
          current={picked.version ?? ""}
          onPick={(version) => update(picking!, { version })}
          onClose={() => setPicking(undefined)}
        />
      )}
    </>
  );
}

export function AddNodeDialog({
  network,
  initial,
  running,
  onClose,
  onAdded,
}: {
  network: string;
  initial: NodeKind;
  running: boolean;
  onClose: () => void;
  onAdded: (name: string) => void;
}) {
  const spec = useSpec(network);
  const taken = spec.data?.node.map((n) => n.name) ?? [];
  const [kind, setKind] = useState(offered.find((k) => k === initial) ?? "lnd");
  const [renamed, setRenamed] = useState<string>();
  const draft = useQuery({
    queryKey: ["draft", network, kind, taken],
    queryFn: () => api.draftNode(kind, taken),
    enabled: spec.isSuccess,
  });
  const name = renamed ?? draft.data?.name ?? "";
  const images = useImages();
  const chain = spec.data?.node.find((n) => n.kind === "bitcoind");
  const bitcoind = neededBitcoind([kind], spec.data?.node ?? [], images.data);
  const add = useAction(async (node: NodeSpec) => {
    if (chain && bitcoind) {
      await api.configureNode(network, { ...chain, version: bitcoind });
      if (running) await api.startNode(network, chain.name);
    }
    await api.addNode(network, node);
    if (running) await api.startNode(network, node.name);
  }, `${name} added`);
  return (
    <FormDialog
      title="Add node"
      submit={bitcoind ? "Update and add node" : "Add node"}
      busy={add.pending}
      disabled={!draft.data || !images.data}
      onClose={onClose}
      onSubmit={() => draft.data && add.run([{ ...draft.data, name }], () => onAdded(name))}
    >
      <Segmented
        label="Implementation"
        options={offered}
        names={{
          lnd: kinds.lnd.label,
          cln: kinds.cln.label,
          eclair: kinds.eclair.label,
          litd: kinds.litd.label,
        }}
        value={kind}
        onChange={setKind}
      />
      <NameField
        problem={taken.includes(name) ? "Another node has this name" : undefined}
        value={name}
        onChange={(e) => setRenamed(e.target.value)}
      />
      <p className="text-muted">
        Uses version {draft.data?.version ?? "…"}.{" "}
        {running ? "It starts right away." : "It starts with the network."}
      </p>
      {chain && bitcoind && (
        <p className="rounded-lg border border-warn/40 bg-warn/8 px-3 py-2">
          Eclair needs a newer Bitcoin Core, so {chain.name} moves from{" "}
          {chain.version ?? "its version"} to {bitcoind}
          {running && " and restarts"}. It keeps its blocks and wallets. Going back to the older
          version may not work.
        </p>
      )}
    </FormDialog>
  );
}

export function DeleteDialog({ network, onClose }: { network: string; onClose: () => void }) {
  const remove = useAction(api.remove, `${network} deleted`);
  const snapshots = useSnapshots(network).data?.length;
  return (
    <FormDialog
      title={`Delete ${network}?`}
      submit="Delete network"
      danger
      busy={remove.pending}
      onClose={onClose}
      onSubmit={() => remove.run([network], () => (forgetLayout(network), onClose()))}
    >
      <p className="text-muted">
        This removes its containers, channels and balances
        {!!snapshots && (snapshots > 1 ? `, and its ${snapshots} snapshots` : ", and its snapshot")}
        . It cannot be undone.
      </p>
    </FormDialog>
  );
}

interface RenameProps {
  network: string;
  node: string;
  running: boolean;
  taken: string[];
  onClose: () => void;
  /** Runs around the rename, so that what is shown under the old name can follow. */
  onRename: (to: string) => void;
  onRenamed: (to: string) => void;
}

export function RenameNodeDialog({
  network,
  node,
  running,
  taken,
  onClose,
  onRename,
  onRenamed,
}: RenameProps) {
  const [name, setName] = useState(node);
  const rename = useAction(async (to: string) => {
    onRename(to);
    await api.renameNode(network, node, to);
    onRenamed(to);
    if (running) await api.startNode(network, to);
  }, `${node} is now ${name}`);
  return (
    <FormDialog
      title={`Rename ${node}`}
      submit="Rename"
      busy={rename.pending}
      disabled={name === node}
      onClose={onClose}
      onSubmit={() => rename.run([name], onClose)}
    >
      <NameField
        problem={name !== node && taken.includes(name) ? "Another node has this name" : undefined}
        onFocus={(e) => e.target.select()}
        value={name}
        onChange={(e) => setName(e.target.value)}
      />
      <p className="text-muted">
        It keeps its wallet, channels and ports.{" "}
        {running && "The node restarts to use the new name."}
      </p>
    </FormDialog>
  );
}

export function RemoveNodeDialog({
  network,
  node,
  onClose,
}: {
  network: string;
  node: string;
  onClose: () => void;
}) {
  const remove = useAction(api.removeNode, `${node} removed`);
  return (
    <FormDialog
      title={`Remove ${node}?`}
      submit="Remove node"
      danger
      busy={remove.pending}
      onClose={onClose}
      onSubmit={() => remove.run([network, node], onClose)}
    >
      <p className="text-muted">
        This deletes the node and its wallet. Funds in its channels stay locked until the other side
        force closes. It cannot be undone.
      </p>
    </FormDialog>
  );
}
