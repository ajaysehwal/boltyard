import {
  ArrowLeft,
  Check,
  Copy,
  KeyRound,
  LoaderCircle,
  Plus,
  Smartphone,
  Table2,
  Unplug,
} from "lucide-react";
import { type ReactNode, useState } from "react";
import { api } from "../api";
import type { LncAccess } from "../bindings/LncAccess";
import type { LncSession } from "../bindings/LncSession";
import type { LncStatus } from "../bindings/LncStatus";
import type { NodeState } from "../bindings/NodeState";
import { useAction, useCopy, useLncSessions } from "../store";
import {
  Button,
  Dialog,
  DialogForm,
  Field,
  IconButton,
  Row,
  Section,
  Segmented,
  Select,
} from "../ui";

/** Every app uses this one unless told otherwise. */
const MAILBOX = "mailbox.terminal.lightning.today:443";

const accessNames: Record<LncAccess, string> = { "read-only": "Read-only", admin: "Admin" };
const durations = { 1: "1 day", 7: "7 days", 30: "30 days", 90: "90 days", 365: "1 year" };
const statuses: Record<LncStatus, { label: string; dot: string }> = {
  waiting: { label: "Waiting for app", dot: "bg-warn animate-pulse" },
  paired: { label: "Paired", dot: "bg-ok" },
  revoked: { label: "Revoked", dot: "bg-danger" },
  expired: { label: "Expired", dot: "bg-muted/50" },
  unused: { label: "Never used", dot: "bg-muted/50" },
};

const isOpen = (s: LncSession) => s.ended_at === null;

const clock = (at: Date) => at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
/** Seconds since 1970 as a time if that was today, otherwise as a date. */
function when(seconds: number) {
  const at = new Date(seconds * 1000);
  if (at.toDateString() === new Date().toDateString()) return `Today, ${clock(at)}`;
  return at.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
}

interface Props {
  network: string;
  node: NodeState;
}

type View = "list" | "new" | { session: string };

/** Lets apps connect with a pairing phrase instead of an address, a certificate and a macaroon. */
export function LightningNodeConnect({ network, node }: Props) {
  const turnOn = useAction(
    (n: string) => api.setLnc(network, n, true),
    `Apps can be paired with ${node.name} now`,
  );
  const { data: sessions } = useLncSessions(network, node.name, node.lnc);
  const [view, setView] = useState<View>();
  const count = (status: LncStatus) => sessions?.filter((s) => s.status === status).length ?? "…";

  if (!node.lnc) {
    return (
      <Section title="Lightning Node Connect">
        <p className="text-muted">
          Lets apps connect from anywhere with a pairing phrase. Restarts the node, and downloads
          Lightning Terminal the first time, about 300 MB.
        </p>
        <Button icon={Smartphone} busy={turnOn.pending} onClick={() => turnOn.run([node.name])}>
          {turnOn.pending ? "Turning on…" : "Turn on"}
        </Button>
      </Section>
    );
  }
  return (
    <Section title="Lightning Node Connect">
      <div>
        <Row label="Paired apps">{count("paired")}</Row>
        <Row label="Waiting for an app">{count("waiting")}</Row>
      </div>
      <div className="grid grid-cols-2 gap-2">
        <Button icon={Table2} onClick={() => setView("list")}>
          Sessions
        </Button>
        <Button icon={Plus} onClick={() => setView("new")}>
          New session
        </Button>
      </div>
      {view && (
        <LncDialog
          network={network}
          node={node.name}
          initial={view}
          onClose={() => setView(undefined)}
        />
      )}
    </Section>
  );
}

interface DialogProps {
  network: string;
  node: string;
  initial?: View;
  onClose: () => void;
}

/** Everything about the sessions of a node: the list, a new one, and the phrase of one. */
export function LncDialog({ network, node, initial = "list", onClose }: DialogProps) {
  const [view, setView] = useState<View>(initial);
  const { data: sessions, error } = useLncSessions(network, node, true);
  const shown = typeof view === "object" ? sessions?.find((s) => s.id === view.session) : undefined;
  const back = () => setView("list");
  const title =
    view === "new"
      ? `New session for ${node}`
      : shown
        ? `Pair ${shown.label} with ${node}`
        : `Sessions of ${node}`;
  return (
    <Dialog
      title={title}
      size={view === "new" || shown ? "small" : "large"}
      leading={
        view !== "list" && <IconButton icon={ArrowLeft} label="All sessions" onClick={back} />
      }
      onClose={onClose}
    >
      {view === "new" ? (
        <NewSession
          network={network}
          node={node}
          onCancel={back}
          onCreated={(session) => setView({ session })}
        />
      ) : shown ? (
        <Pairing session={shown} onDone={back} />
      ) : (
        <Sessions
          network={network}
          node={node}
          sessions={sessions}
          error={error}
          onNew={() => setView("new")}
          onPair={(session) => setView({ session })}
          onClose={onClose}
        />
      )}
    </Dialog>
  );
}

interface SessionsProps {
  network: string;
  node: string;
  sessions?: LncSession[];
  error: unknown;
  onNew: () => void;
  onPair: (id: string) => void;
  onClose: () => void;
}

const lists = ["active", "past"] as const;

function Sessions({ network, node, sessions, error, onNew, onPair, onClose }: SessionsProps) {
  const [list, setList] = useState<(typeof lists)[number]>("active");
  const turnOff = useAction(
    () => api.setLnc(network, node, false),
    `${node} no longer uses Lightning Node Connect`,
  );
  const active = sessions?.filter(isOpen) ?? [];
  const past = sessions?.filter((s) => !isOpen(s)) ?? [];
  const rows = list === "active" ? active : past;
  return (
    <>
      <div className="flex items-center justify-between px-5 pt-4 pb-3">
        <Segmented
          label="Which sessions"
          options={lists}
          names={{ active: `Active ${active.length}`, past: `Past ${past.length}` }}
          value={list}
          onChange={setList}
        />
        <Button variant="primary" icon={Plus} onClick={onNew}>
          New session
        </Button>
      </div>
      <div className="h-80 overflow-y-auto border-y border-line">
        {error ? (
          <Empty>{String(error)}</Empty>
        ) : !sessions ? (
          <Empty>Loading…</Empty>
        ) : rows.length ? (
          <table className="w-full table-fixed text-left">
            <thead className="sticky top-0 z-10 bg-surface text-muted shadow-[inset_0_-1px_var(--line)]">
              <tr className="*:h-9 *:px-2 *:font-medium *:first:pl-5 *:last:pr-5">
                <th>App</th>
                <th className="w-24">Access</th>
                <th className="w-36">Status</th>
                <th className="w-30">Created</th>
                <th className="w-30">{list === "active" ? "Expires" : "Ended"}</th>
                {list === "active" && (
                  <th className="w-26">
                    <span className="sr-only">Actions</span>
                  </th>
                )}
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {rows.map((s) => (
                <SessionRow
                  key={s.id}
                  network={network}
                  node={node}
                  session={s}
                  onPair={() => onPair(s.id)}
                />
              ))}
            </tbody>
          </table>
        ) : list === "active" ? (
          <Empty>No app can use {node} yet. Create a session to get a pairing phrase.</Empty>
        ) : (
          <Empty>Sessions that were revoked, expired or never used show up here.</Empty>
        )}
      </div>
      <footer className="flex items-center justify-between gap-6 px-5 py-3">
        <p className="text-muted">
          Unless a session names another server, apps reach {node} through{" "}
          <span className="select-text">{MAILBOX}</span>, which cannot read their traffic.
        </p>
        <Button
          busy={turnOff.pending}
          title="Restarts the node. Sessions work again when you turn it back on."
          onClick={() => turnOff.run([], onClose)}
        >
          Turn off
        </Button>
      </footer>
    </>
  );
}

const Empty = ({ children }: { children: ReactNode }) => (
  <p className="grid h-full place-items-center px-16 text-center break-words text-muted select-text">
    {children}
  </p>
);

function SessionRow({
  network,
  node,
  session,
  onPair,
}: {
  network: string;
  node: string;
  session: LncSession;
  onPair: () => void;
}) {
  const { id, label, access, status, mailbox, created_at, expires_at, ended_at } = session;
  const revoke = useAction(
    () => api.revokeLncSession(network, node, id),
    `${label} can no longer use ${node}`,
  );
  // Revoking cannot be undone, so it takes a second click in the same place.
  const [sure, setSure] = useState(false);
  return (
    <tr className="h-12 *:px-2 *:py-1.5 *:first:pl-5 *:last:pr-5 hover:bg-hover/50">
      <td>
        <p title={label} className="truncate font-medium select-text">
          {label}
        </p>
        {mailbox !== MAILBOX && (
          <p
            title={`Mailbox server: ${mailbox}`}
            className="truncate text-[12px] text-muted select-text"
          >
            Through {mailbox}
          </p>
        )}
      </td>
      <td>{accessNames[access]}</td>
      <td>
        <span className="flex items-center gap-2">
          <span aria-hidden className={`size-2 shrink-0 rounded-full ${statuses[status].dot}`} />
          {statuses[status].label}
        </span>
      </td>
      <td className="text-muted tabular-nums">{when(created_at)}</td>
      <td className="text-muted tabular-nums">{when(ended_at ?? expires_at)}</td>
      {ended_at === null && (
        <td>
          <div className="flex justify-end gap-1">
            {status === "waiting" && !sure && (
              <IconButton icon={KeyRound} label={`Show the phrase for ${label}`} onClick={onPair} />
            )}
            {sure || revoke.pending ? (
              <Button
                autoFocus
                variant="danger"
                busy={revoke.pending}
                onBlur={() => setSure(false)}
                onClick={() => revoke.run([], () => setSure(false))}
              >
                Revoke
              </Button>
            ) : (
              <IconButton icon={Unplug} label={`Revoke ${label}`} onClick={() => setSure(true)} />
            )}
          </div>
        </td>
      )}
    </tr>
  );
}

function NewSession({
  network,
  node,
  onCancel,
  onCreated,
}: {
  network: string;
  node: string;
  onCancel: () => void;
  onCreated: (id: string) => void;
}) {
  const [label, setLabel] = useState("");
  const [access, setAccess] = useState<LncAccess>("read-only");
  const [days, setDays] = useState(30);
  const [mailbox, setMailbox] = useState(MAILBOX);
  const [anyCertificate, setAnyCertificate] = useState(false);
  const add = useAction(api.addLncSession);
  const own = mailbox.trim() !== MAILBOX;
  return (
    <DialogForm
      submit="Create session"
      busy={add.pending}
      onCancel={onCancel}
      onSubmit={() =>
        add.run(
          [
            network,
            node,
            {
              label,
              access,
              days,
              mailbox: mailbox.trim(),
              any_certificate: own && anyCertificate,
            },
          ],
          ({ id }) => onCreated(id),
        )
      }
    >
      <div className="grid grid-cols-2 gap-4">
        <Field
          label="Name of the app"
          value={label}
          required
          autoFocus
          maxLength={50}
          placeholder="My app"
          onChange={(e) => setLabel(e.target.value)}
        />
        <Select
          label="Expires after"
          value={days}
          onChange={(e) => setDays(Number(e.target.value))}
        >
          {Object.entries(durations).map(([value, name]) => (
            <option key={value} value={value}>
              {name}
            </option>
          ))}
        </Select>
      </div>
      <div className="flex flex-col gap-1.5">
        <span className="text-muted">Access</span>
        <Segmented
          label="Access"
          options={["read-only", "admin"]}
          names={accessNames}
          value={access}
          onChange={setAccess}
        />
        <p className="text-muted">
          {access === "admin"
            ? "The app can do everything, such as pay and create invoices."
            : "The app can see everything, but not pay or create invoices."}
        </p>
      </div>
      <Field
        label="Mailbox server"
        value={mailbox}
        required
        pattern=".+:[0-9]+"
        title="A host and a port, such as mailbox.example.com:443"
        onChange={(e) => setMailbox(e.target.value)}
      />
      {own ? (
        <label className="-mt-1 flex items-center gap-2">
          <input
            type="checkbox"
            checked={anyCertificate}
            onChange={(e) => setAnyCertificate(e.target.checked)}
            className="accent-accent"
          />
          Accept any certificate from this server
        </label>
      ) : (
        <p className="-mt-2 text-muted">
          Run by Lightning Labs. The app has to use the same server.
        </p>
      )}
    </DialogForm>
  );
}

/** Shows a phrase until an app has used it, and then says so. */
function Pairing({ session, onDone }: { session: LncSession; onDone: () => void }) {
  const { label, access, status, phrase, mailbox, pair_before, expires_at } = session;
  const copy = useCopy();
  return (
    <>
      <div className="flex flex-col gap-4 p-5">
        {phrase ? (
          <>
            <p className="text-muted">Enter this phrase in {label}. It works for one app.</p>
            <ol
              aria-label="Pairing phrase"
              className="grid grid-flow-col grid-cols-2 grid-rows-5 gap-2"
            >
              {phrase.split(" ").map((word, i) => (
                // A phrase can contain a word twice.
                <li
                  key={i}
                  className="flex items-baseline gap-2 rounded-md border border-line bg-canvas px-2.5 py-1.5"
                >
                  <span aria-hidden className="w-4 text-right text-[11px] text-muted tabular-nums">
                    {i + 1}
                  </span>
                  <span className="font-mono text-[12.5px] select-text">{word}</span>
                </li>
              ))}
            </ol>
            <Button variant="primary" icon={Copy} onClick={() => copy("Pairing phrase", phrase)}>
              Copy phrase
            </Button>
            <p role="status" className="flex items-center gap-2.5">
              <LoaderCircle size={15} aria-hidden className="animate-spin text-accent" />
              Waiting for the app, until {clock(new Date(pair_before * 1000))}
            </p>
          </>
        ) : status === "paired" ? (
          <p role="status" className="flex items-center gap-2.5 py-6 text-[15px] font-medium">
            <Check size={18} aria-hidden className="text-ok" />
            {label} is paired
          </p>
        ) : (
          <p role="status" className="py-6">
            This phrase no longer works. Create a new session to pair {label}.
          </p>
        )}
        <div className="border-t border-line pt-3">
          <Row label="Access">{accessNames[access]}</Row>
          <Row label="Expires">{when(expires_at)}</Row>
          <Row label="Mailbox server">{mailbox}</Row>
        </div>
      </div>
      <footer className="flex justify-end border-t border-line px-5 py-3">
        <Button onClick={onDone}>{phrase ? "All sessions" : "Done"}</Button>
      </footer>
    </>
  );
}
