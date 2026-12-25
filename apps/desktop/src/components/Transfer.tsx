import { CircleMinus, Info, type LucideIcon, TriangleAlert } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { ImportPlan } from "../bindings/ImportPlan";
import type { NoteKind } from "../bindings/NoteKind";
import { placeImported } from "../layout";
import { useAction, usePower } from "../store";
import { when } from "../time";
import { firstFree, FormDialog, KindMark, NameField, sats } from "../ui";

const TAKEN = "Another network has this name";

export function ExportDialog({ network, onClose }: { network: string; onClose: () => void }) {
  const power = usePower();
  const pick = useAction(api.pickExport);
  return (
    <FormDialog
      title={`Export ${network}`}
      submit="Choose file…"
      busy={pick.pending || !!power.change(network)}
      onClose={onClose}
      onSubmit={() =>
        pick.run([network], (picked) => {
          if (!picked) return;
          // The network shows the progress, so nothing has to wait here.
          power.export.run([network]);
          onClose();
        })
      }
    >
      <p className="text-muted">
        Saves every wallet, channel and balance, and where the nodes are on the canvas, to one file.
        It can be imported on any computer with Boltyard. A running network pauses for a few
        seconds.
      </p>
      <Warning>
        The file contains the private keys of every node. Share it only with people who may use
        them.
      </Warning>
    </FormDialog>
  );
}

const Warning = ({ children }: { children: string }) => (
  <p className="flex gap-2.5 rounded-lg border border-warn/40 bg-warn/8 px-3 py-2.5">
    <TriangleAlert size={15} aria-hidden className="mt-0.5 shrink-0 text-warn" />
    <span className="min-w-0 break-words select-text">{children}</span>
  </p>
);

interface ImportProps {
  plan: ImportPlan;
  taken: string[];
  onClose: () => void;
  onImported: (name: string) => void;
}

const notes: Record<NoteKind, { label: string; icon: LucideIcon; color: string }> = {
  warning: { label: "Warning", icon: TriangleAlert, color: "text-warn" },
  "left-out": { label: "Left out", icon: CircleMinus, color: "text-danger" },
  changed: { label: "Changed", icon: Info, color: "text-muted" },
};
const order = Object.keys(notes) as NoteKind[];

/** Shows what a file contains, and what of it will be different here, before importing it. */
export function ImportDialog({ plan, taken, onClose, onImported }: ImportProps) {
  const [name, setName] = useState(plan.name);
  const load = useAction(async (name: string) => {
    const imported = await api.import(name);
    placeImported(imported);
    return imported.name;
  }, `${name} imported`);
  const details = [
    plan.source === "polar" ? "Exported from Polar" : "Exported from Boltyard",
    plan.created_at && when(plan.created_at),
    `${sats(Math.max(1, Math.round(plan.size_bytes / 1e6)))} MB`,
  ];
  const sorted = plan.notes.toSorted((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind));
  return (
    <FormDialog
      title="Import network"
      size="medium"
      submit="Import"
      busy={load.pending}
      onClose={onClose}
      onSubmit={() => load.run([name], onImported)}
    >
      <NameField
        problem={taken.includes(name) ? TAKEN : undefined}
        value={name}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setName(e.target.value)}
      />
      <div className="flex flex-col gap-1.5">
        <span className="text-muted">{details.filter(Boolean).join(" · ")}</span>
        <ul className="max-h-56 divide-y divide-line overflow-y-auto rounded-lg border border-line">
          {plan.nodes.map((node) => (
            <li key={node.name} className="flex h-9 items-center gap-2 px-3">
              <span className="w-10">
                <KindMark kind={node.kind} />
              </span>
              <span className="truncate font-medium select-text">{node.name}</span>
              {node.was && <span className="truncate text-muted">was {node.was}</span>}
              <span
                title={node.version}
                className="ml-auto max-w-1/2 truncate font-mono text-[12px] text-muted select-text"
              >
                {node.version}
              </span>
            </li>
          ))}
        </ul>
      </div>
      <p className="text-muted">
        These nodes keep their wallets, channels and balances. Nothing starts until you start it.
      </p>
      {sorted.length > 0 && (
        <ul
          aria-label="What will be different"
          className="flex max-h-52 flex-col gap-2.5 overflow-y-auto rounded-lg border border-line bg-canvas px-3 py-2.5"
        >
          {sorted.map(({ kind, text }, i) => {
            const { label, icon: Icon, color } = notes[kind];
            return (
              <li key={i} className="flex gap-2.5">
                <Icon
                  size={15}
                  role="img"
                  aria-label={label}
                  className={`mt-0.5 shrink-0 ${color}`}
                />
                <span className="min-w-0 break-words select-text">
                  {kind === "left-out" && <strong className="font-semibold">Left out: </strong>}
                  {text}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </FormDialog>
  );
}

interface DuplicateProps {
  network: string;
  taken: string[];
  onClose: () => void;
  /** Goes on with a new network that only has the same nodes. */
  onNodesOnly: () => void;
}

const contents = [
  {
    value: "everything",
    title: "Everything",
    detail:
      "With all wallets, channels and balances. Both networks have the same keys, so only one of them can run at a time.",
  },
  {
    value: "nodes",
    title: "Only the nodes",
    detail: "The same nodes and settings, with new and empty wallets. You can change them first.",
  },
] as const;

export function DuplicateDialog({ network, taken, onClose, onNodesOnly }: DuplicateProps) {
  const [name, setName] = useState(() => {
    const wanted = `${network}-copy`;
    return wanted.length <= 32 && !taken.includes(wanted) ? wanted : firstFree("copy", taken);
  });
  const [content, setContent] = useState<(typeof contents)[number]["value"]>("everything");
  const { duplicate, change } = usePower();
  const everything = content === "everything";
  return (
    <FormDialog
      title={`Duplicate ${network}`}
      submit={everything ? "Duplicate" : "Continue"}
      busy={everything && !!change(network)}
      onClose={onClose}
      onSubmit={() => {
        if (!everything) return onNodesOnly();
        duplicate.run([network, name]);
        onClose();
      }}
    >
      <fieldset className="flex flex-col gap-2">
        <legend className="sr-only">What to copy</legend>
        {contents.map(({ value, title, detail }) => (
          <label
            key={value}
            className="flex gap-2.5 rounded-lg border border-line px-3 py-2.5 hover:border-line-strong has-checked:border-accent has-checked:bg-accent/5"
          >
            <input
              type="radio"
              name="content"
              checked={content === value}
              onChange={() => setContent(value)}
              className="mt-1 self-start accent-accent"
            />
            <span className="flex flex-col gap-0.5">
              <span className="font-medium">{title}</span>
              <span className="text-muted">{detail}</span>
            </span>
          </label>
        ))}
      </fieldset>
      {everything && (
        <>
          <NameField
            problem={taken.includes(name) ? TAKEN : undefined}
            value={name}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setName(e.target.value)}
          />
          <p className="text-muted">A running network pauses for a few seconds.</p>
        </>
      )}
    </FormDialog>
  );
}
