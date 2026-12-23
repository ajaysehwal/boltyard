import { Plus, Smartphone, Unplug } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { LncAccess } from "../bindings/LncAccess";
import type { LncSession } from "../bindings/LncSession";
import type { NodeState } from "../bindings/NodeState";
import { useAction, useLncSessions } from "../store";
import { Button, CopyRow, Field, FormDialog, IconButton, Section, Segmented, Select } from "../ui";
import { QrToggle } from "./Qr";

/** Every app uses this one unless told otherwise. */
const MAILBOX = "mailbox.terminal.lightning.today:443";

const accessNames: Record<LncAccess, string> = { "read-only": "Read-only", admin: "Admin" };
const durations = { 1: "1 day", 7: "7 days", 30: "30 days", 90: "90 days", 365: "1 year" };

const time = (seconds: number) => new Date(seconds * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
const day = (seconds: number) => new Date(seconds * 1000).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });

interface Props {
  network: string;
  node: NodeState;
}

/** Lets apps connect with a pairing phrase instead of an address, a certificate and a macaroon. */
export function LightningNodeConnect({ network, node }: Props) {
  const turnOn = useAction((n: string) => api.setLnc(network, n, true), `Apps can be paired with ${node.name} now`);
  const turnOff = useAction((n: string) => api.setLnc(network, n, false), `${node.name} no longer uses Lightning Node Connect`);
  const revoke = useAction((id: string) => api.revokeLncSession(network, node.name, id), "The app is disconnected");
  const { data: sessions, error } = useLncSessions(network, node.name, node.lnc);
  const [adding, setAdding] = useState(false);

  if (!node.lnc) {
    return (
      <Section title="Lightning Node Connect">
        <p className="text-muted">Lets apps connect from anywhere with a pairing phrase. Restarts the node, and downloads Lightning Terminal the first time, about 300 MB.</p>
        <Button icon={Smartphone} busy={turnOn.pending} onClick={() => turnOn.run([node.name])}>
          {turnOn.pending ? "Turning on…" : "Turn on"}
        </Button>
      </Section>
    );
  }
  return (
    <Section title="Lightning Node Connect">
      <p className="text-muted">Every app needs a phrase of its own. Apps and this node meet at a mailbox server on the internet, which cannot read their traffic.</p>
      {error && <p className="break-words text-warn select-text">{String(error)}</p>}
      {!!sessions?.length && (
        <ul aria-label="Apps" className="flex flex-col gap-3">
          {sessions.map((s) => (
            <Session key={s.id} session={s} revoking={revoke.pending} onRevoke={() => revoke.run([s.id])} />
          ))}
        </ul>
      )}
      <Button icon={Plus} onClick={() => setAdding(true)}>
        Add app
      </Button>
      <Button busy={turnOff.pending} disabled={turnOn.pending} onClick={() => turnOff.run([node.name])}>
        Turn off and restart node
      </Button>
      {adding && <AddApp network={network} node={node.name} onClose={() => setAdding(false)} />}
    </Section>
  );
}

function Session({ session, revoking, onRevoke }: { session: LncSession; revoking: boolean; onRevoke: () => void }) {
  const { label, access, phrase, mailbox, pair_before, expires_at } = session;
  return (
    <li className="flex flex-col gap-2.5 rounded-lg border border-line p-3">
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <p className="truncate font-medium">{label}</p>
          <p className="text-muted">
            {accessNames[access]}, until {day(expires_at)}
          </p>
          <p className="truncate text-muted" title={mailbox}>
            Through {mailbox}
          </p>
        </div>
        <IconButton icon={Unplug} label={`Disconnect ${label}`} disabled={revoking} onClick={onRevoke} />
      </div>
      {phrase ? (
        <>
          <CopyRow label="Pairing phrase" value={phrase} />
          <QrToggle label={`QR code with the pairing phrase for ${label}`} value={phrase} />
          <p className="text-muted">Enter it in the app before {time(pair_before)}. It works once.</p>
        </>
      ) : (
        <p className="text-ok">Paired</p>
      )}
    </li>
  );
}

function AddApp({ network, node, onClose }: { network: string; node: string; onClose: () => void }) {
  const [label, setLabel] = useState("");
  const [access, setAccess] = useState<LncAccess>("read-only");
  const [days, setDays] = useState(30);
  const [mailbox, setMailbox] = useState(MAILBOX);
  const [anyCertificate, setAnyCertificate] = useState(false);
  const add = useAction(api.addLncSession, ({ label }) => `Enter the phrase in ${label} within 10 minutes`);
  const own = mailbox.trim() !== MAILBOX;
  return (
    <FormDialog
      title={`Pair an app with ${node}`}
      submit="Create phrase"
      busy={add.pending}
      onClose={onClose}
      onSubmit={() => add.run([network, node, { label, access, days, mailbox: mailbox.trim(), any_certificate: own && anyCertificate }], onClose)}
    >
      <Field label="Name of the app" value={label} required maxLength={50} placeholder="My app" onChange={(e) => setLabel(e.target.value)} />
      <div className="flex flex-col gap-1.5">
        <span className="text-muted">Permissions</span>
        <Segmented label="Permissions" options={["read-only", "admin"]} names={accessNames} value={access} onChange={setAccess} />
        <p className="text-muted">{access === "admin" ? "It can do everything, such as pay and create invoices." : "It can see everything, but not pay or create invoices."}</p>
      </div>
      <Select label="Expires after" value={days} onChange={(e) => setDays(Number(e.target.value))}>
        {Object.entries(durations).map(([value, name]) => (
          <option key={value} value={value}>
            {name}
          </option>
        ))}
      </Select>
      <Field label="Mailbox server" value={mailbox} required pattern=".+:[0-9]+" title="A host and a port, such as mailbox.example.com:443" onChange={(e) => setMailbox(e.target.value)} />
      {own ? (
        <label className="-mt-1 flex items-center gap-2">
          <input type="checkbox" checked={anyCertificate} onChange={(e) => setAnyCertificate(e.target.checked)} className="accent-accent" />
          Accept any certificate from this server
        </label>
      ) : (
        <p className="-mt-2 text-muted">Run by Lightning Labs. The app has to use the same server.</p>
      )}
    </FormDialog>
  );
}
