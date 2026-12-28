import { Copy, ExternalLink } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { ConnectInfo } from "../bindings/ConnectInfo";
import type { NodeState } from "../bindings/NodeState";
import type { Secret } from "../bindings/Secret";
import { useAction, useConnectInfo, useCopy, useSavedKeys } from "../store";
import { Button, CopyRow, Section, Segmented, Select } from "../ui";

interface Props {
  network: string;
  node: NodeState;
}

/** The form that is not a value but the path of a file. */
const FILE = "File";

/** What software needs to use a node: where it is, how to log in, and what to trust. */
export function Connection({ network, node }: Props) {
  const { data: info, error } = useConnectInfo(network, node.name);
  if (error)
    return (
      <Section title="Addresses">
        <p className="break-words text-warn select-text">{String(error)}</p>
      </Section>
    );
  if (!info)
    return (
      <Section title="Addresses">
        <p className="text-muted">Loading…</p>
      </Section>
    );
  return (
    <>
      <Addresses node={node} info={info} />
      <Logins network={network} node={node} info={info} />
      {info.certificates.length > 0 && <Certificates network={network} node={node} info={info} />}
      <Section title="Command line">
        <CopyRow label="Shell command" value={info.shell} />
      </Section>
    </>
  );
}

function Addresses({ node, info }: { node: NodeState; info: ConnectInfo }) {
  const open = useAction(api.openDocs);
  return (
    <Section title="Addresses">
      {info.addresses.map((a) => (
        <CopyRow key={a.label} label={a.label} value={a.value} />
      ))}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted">
        API docs
        {info.docs.map(({ label, value }) => (
          <button
            key={label}
            type="button"
            title={value}
            onClick={() => open.run([node.kind, label])}
            className="inline-flex items-center gap-1 text-text hover:text-accent"
          >
            {label}
            <ExternalLink size={12} aria-hidden />
          </button>
        ))}
      </div>
    </Section>
  );
}

function Logins({ network, node, info }: Props & { info: ConnectInfo }) {
  const [name, setName] = useState("");
  const copy = useCopy();
  const login = info.logins.find((l) => l.name === name) ?? info.logins[0];
  if (!login) return null;
  const { curl, secrets } = login;
  // What people look for, except where it takes a name and a password.
  const title = secrets.length === 1 ? secrets[0]!.label : "Login";
  return (
    <Section title={title}>
      {info.logins.length > 1 && (
        <Select label="Permission" value={login.name} onChange={(e) => setName(e.target.value)}>
          {info.logins.map((l) => (
            <option key={l.name}>{l.name}</option>
          ))}
        </Select>
      )}
      <p className="text-muted">{login.about}</p>
      <Secrets network={network} node={node} secrets={secrets} />
      {login.links.map(({ label, value }) => (
        <CopyRow key={label} label={label} value={value} />
      ))}
      <div className="flex gap-2">
        <Button
          icon={Copy}
          className="flex-1"
          title={login.env}
          onClick={() => copy("Lines for .env", login.env)}
        >
          Copy .env
        </Button>
        {curl && (
          <Button
            icon={Copy}
            className="flex-1"
            title={curl}
            onClick={() => copy("curl command", curl)}
          >
            Copy curl
          </Button>
        )}
      </div>
    </Section>
  );
}

function Certificates({ network, node, info }: Props & { info: ConnectInfo }) {
  return (
    <Section title="Certificates">
      {node.kind === "cln" && (
        <p className="text-muted">
          REST needs only the first. Whoever has the client key can do everything over gRPC.
        </p>
      )}
      <Secrets network={network} node={node} secrets={info.certificates} />
    </Section>
  );
}

/** Secrets that come in the same forms, with one choice for all of them. */
function Secrets({ network, node, secrets }: Props & { secrets: Secret[] }) {
  const [picked, setPicked] = useState("");
  const formats = secrets[0]?.formats.map((f) => f.label) ?? [];
  if (secrets.some((s) => s.file)) formats.push(FILE);
  const format = formats.includes(picked) ? picked : (formats[0] ?? "");
  const saved = useSavedKeys(network, node.name, format === FILE);
  return (
    <>
      {formats.length > 1 && (
        <Segmented label="Format" options={formats} value={format} onChange={setPicked} />
      )}
      {format === FILE && saved.isPending && <p className="text-muted">Saving…</p>}
      {format === FILE && saved.error && (
        <p className="break-words text-warn select-text">{String(saved.error)}</p>
      )}
      {secrets.map(({ label, file, formats }) => {
        const value =
          format === FILE
            ? saved.data && `${saved.data}/${file}`
            : formats.find((f) => f.label === format)?.value;
        // A path is too long to show the name at its end.
        const title = format === FILE ? (file ?? label) : label;
        return value && <CopyRow key={label} label={title} value={value} />;
      })}
      {format === FILE && saved.data && (
        <p className="text-muted">
          Saved on this Mac. Only you can read the files, and they go away with the node.
        </p>
      )}
    </>
  );
}
