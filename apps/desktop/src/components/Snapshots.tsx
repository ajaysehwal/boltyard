import { ArrowLeft, Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { Snapshot } from "../bindings/Snapshot";
import { useAction, useNetwork, usePower, useSnapshots } from "../store";
import { when } from "../time";
import {
  Button,
  ConfirmButton,
  Dialog,
  DialogForm,
  Empty,
  firstFree,
  IconButton,
  NameField,
  sats,
} from "../ui";

const LONGEST_NAME = 32;

const size = (bytes: number) => `${sats(Math.max(1, Math.round(bytes / 1e6)))} MB`;

export type SnapshotsView = "list" | "save" | { restore: string } | { rename: string };

interface Props {
  network: string;
  initial?: SnapshotsView;
  onClose: () => void;
}

/** Everything about the snapshots of a network: the list, a new one, and going back to one. */
export function SnapshotsDialog({ network, initial = "list", onClose }: Props) {
  const [view, setView] = useState<SnapshotsView>(initial);
  const { data: snapshots, error } = useSnapshots(network);
  const taken = snapshots?.map((s) => s.name) ?? [];
  const back = () => setView("list");
  const title =
    view === "list"
      ? `Snapshots of ${network}`
      : view === "save"
        ? `Save a snapshot of ${network}`
        : "restore" in view
          ? `Restore ${view.restore}?`
          : `Rename ${view.rename}`;
  return (
    <Dialog
      title={title}
      size={view === "list" ? "large" : "small"}
      leading={
        view !== "list" && <IconButton icon={ArrowLeft} label="All snapshots" onClick={back} />
      }
      onClose={onClose}
    >
      {view === "list" ? (
        <List network={network} snapshots={snapshots} error={error} onView={setView} />
      ) : view === "save" ? (
        <Save
          network={network}
          taken={taken}
          ready={!!snapshots}
          onCancel={back}
          onDone={onClose}
        />
      ) : "restore" in view ? (
        <Restore
          network={network}
          name={view.restore}
          taken={taken}
          onCancel={back}
          onDone={onClose}
        />
      ) : (
        <Rename network={network} name={view.rename} taken={taken} onDone={back} />
      )}
    </Dialog>
  );
}

interface ListProps {
  network: string;
  snapshots?: Snapshot[];
  error: unknown;
  onView: (view: SnapshotsView) => void;
}

function List({ network, snapshots, error, onView }: ListProps) {
  const busy = !!usePower().change(network);
  return (
    <>
      <div className="h-80 overflow-y-auto border-b border-line">
        {error ? (
          <Empty>{String(error)}</Empty>
        ) : !snapshots ? (
          <Empty>Loading…</Empty>
        ) : snapshots.length ? (
          <table className="w-full table-fixed text-left">
            <thead className="sticky top-0 z-10 bg-surface text-muted shadow-[inset_0_-1px_var(--line)]">
              <tr className="*:h-9 *:px-2 *:font-medium *:first:pl-5 *:last:pr-5">
                <th>Name</th>
                <th className="w-36">Saved</th>
                <th className="w-24">Size</th>
                <th className="w-50">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {snapshots.map((s) => (
                <SnapshotRow
                  key={s.name}
                  network={network}
                  snapshot={s}
                  busy={busy}
                  onView={onView}
                />
              ))}
            </tbody>
          </table>
        ) : (
          <Empty>
            Save {network} the way it is now, and go back to it whenever a test needs the same
            wallets, channels and balances.
          </Empty>
        )}
      </div>
      <footer className="flex items-center justify-between gap-6 px-5 py-3">
        <p className="text-muted">
          Snapshots stay on this computer. They contain the private keys of the nodes.
        </p>
        <Button variant="primary" icon={Plus} disabled={busy} onClick={() => onView("save")}>
          Save snapshot
        </Button>
      </footer>
    </>
  );
}

function SnapshotRow({
  network,
  snapshot: { name, created_at, size_bytes },
  busy,
  onView,
}: {
  network: string;
  snapshot: Snapshot;
  busy: boolean;
  onView: (view: SnapshotsView) => void;
}) {
  const remove = useAction(() => api.removeSnapshot(network, name), `${name} deleted`);
  // Deleting cannot be undone, so it takes a second click in the same place.
  const [sure, setSure] = useState(false);
  return (
    <tr className="h-12 *:px-2 *:py-1.5 *:first:pl-5 *:last:pr-5 hover:bg-hover/50">
      <td>
        <p title={name} className="truncate font-medium select-text">
          {name}
        </p>
      </td>
      <td className="text-muted tabular-nums">{when(created_at)}</td>
      <td className="text-muted tabular-nums">{size(size_bytes)}</td>
      <td>
        <div className="flex justify-end gap-1">
          <Button disabled={busy || remove.pending} onClick={() => onView({ restore: name })}>
            Restore
          </Button>
          {sure || remove.pending ? (
            <ConfirmButton
              busy={remove.pending}
              onDismiss={() => setSure(false)}
              onClick={() => remove.run([])}
            >
              Delete
            </ConfirmButton>
          ) : (
            <>
              <IconButton
                icon={Pencil}
                label={`Rename ${name}`}
                disabled={busy}
                onClick={() => onView({ rename: name })}
              />
              <IconButton
                icon={Trash2}
                label={`Delete ${name}`}
                disabled={busy}
                onClick={() => setSure(true)}
              />
            </>
          )}
        </div>
      </td>
    </tr>
  );
}

const TAKEN = "Another snapshot has this name";

function Save({
  network,
  taken,
  ready,
  onCancel,
  onDone,
}: {
  network: string;
  taken: string[];
  /** Whether the names that are taken are known. */
  ready: boolean;
  onCancel: () => void;
  onDone: () => void;
}) {
  const [typed, setTyped] = useState<string>();
  const { save, change } = usePower();
  const name = typed ?? firstFree("snapshot", taken);
  return (
    <DialogForm
      submit="Save snapshot"
      busy={!!change(network)}
      disabled={!ready}
      onCancel={onCancel}
      onSubmit={() => {
        // The network shows the progress, so nothing has to wait here.
        save.run([network, name]);
        onDone();
      }}
    >
      <NameField
        autoFocus
        problem={taken.includes(name) ? TAKEN : undefined}
        value={name}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setTyped(e.target.value)}
      />
      <p className="text-muted">
        Saves every wallet, channel and balance, and where the nodes are on the canvas. A running
        network pauses for a few seconds.
      </p>
    </DialogForm>
  );
}

function Restore({
  network,
  name,
  taken,
  onCancel,
  onDone,
}: {
  network: string;
  name: string;
  taken: string[];
  onCancel: () => void;
  onDone: () => void;
}) {
  const [saveFirst, setSaveFirst] = useState(true);
  const [backup, setBackup] = useState(() => {
    const wanted = `before-${name}`;
    const fits = wanted.length <= LONGEST_NAME && !taken.includes(wanted);
    return fits ? wanted : firstFree("before-restore", taken);
  });
  const { restore, change } = usePower();
  const { data } = useNetwork(network);
  return (
    <DialogForm
      submit="Restore"
      busy={!!change(network)}
      onCancel={onCancel}
      onSubmit={() => {
        restore.run([network, name, saveFirst ? backup : undefined]);
        onDone();
      }}
    >
      <p className="text-muted">
        {network} goes back to how it was when {name} was saved. Everything that happened since then
        is lost, unless you save it first.
      </p>
      <label className="flex items-center gap-2">
        <input
          type="checkbox"
          checked={saveFirst}
          onChange={(e) => setSaveFirst(e.target.checked)}
          className="accent-accent"
        />
        Save the current state first
      </label>
      {saveFirst && (
        <NameField
          label="Name of the new snapshot"
          problem={taken.includes(backup) ? TAKEN : undefined}
          value={backup}
          onChange={(e) => setBackup(e.target.value)}
        />
      )}
      {data?.nodes.some((n) => n.lnc || n.capabilities?.lnc_built_in) && (
        <p className="text-warn">
          Apps that you revoked in Lightning Node Connect since then can connect again.
        </p>
      )}
    </DialogForm>
  );
}

function Rename({
  network,
  name,
  taken,
  onDone,
}: {
  network: string;
  name: string;
  taken: string[];
  onDone: () => void;
}) {
  const [to, setTo] = useState(name);
  const rename = useAction(api.renameSnapshot, `${name} is now ${to}`);
  return (
    <DialogForm
      submit="Rename"
      busy={rename.pending}
      disabled={to === name}
      onCancel={onDone}
      onSubmit={() => rename.run([network, name, to], onDone)}
    >
      <NameField
        autoFocus
        problem={to !== name && taken.includes(to) ? TAKEN : undefined}
        value={to}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setTo(e.target.value)}
      />
    </DialogForm>
  );
}
