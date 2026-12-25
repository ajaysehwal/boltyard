import { ChevronDown, Trash2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { NodeSpec } from "../bindings/NodeSpec";
import { formatEnv, formatLines, parseEnv, parseLines } from "../config";
import { useAction, useSpec } from "../store";
import { Button, kinds, Section, TextArea } from "../ui";
import { RemoveNodeDialog } from "./Dialogs";
import { VersionDialog } from "./VersionDialog";

const examples: Record<NodeSpec["kind"], string> = {
  bitcoind: "-blockmaxweight=1000000",
  lnd: "--debuglevel=debug",
  cln: "--log-level=debug",
  litd: "--lnd.debuglevel=debug",
  "ldk-server": "--node-alias=custom",
};

export function Config({
  network,
  node,
  running,
}: {
  network: string;
  node: string;
  running: boolean;
}) {
  const spec = useSpec(network).data?.node.find((n) => n.name === node);
  // Remounting on a new saved value resets the form to what is really on disk.
  return spec ? (
    <Editor key={JSON.stringify(spec)} network={network} spec={spec} running={running} />
  ) : null;
}

function Editor({ network, spec, running }: { network: string; spec: NodeSpec; running: boolean }) {
  const [version, setVersion] = useState(spec.version ?? "");
  const [args, setArgs] = useState(formatLines(spec.args));
  const [env, setEnv] = useState(formatEnv(spec.env));
  const [picking, setPicking] = useState(false);
  const [removing, setRemoving] = useState(false);
  const save = useAction(async (node: NodeSpec) => {
    await api.configureNode(network, node);
    if (running) await api.startNode(network, node.name);
  }, `${spec.name} updated`);
  const parsed = parseEnv(env);
  const changed =
    version !== (spec.version ?? "") ||
    args !== formatLines(spec.args) ||
    env !== formatEnv(spec.env);
  return (
    <>
      <form
        className="border-b border-line"
        onSubmit={(e) => {
          e.preventDefault();
          save.run([
            { ...spec, ...(version && { version }), args: parseLines(args), env: parsed.env },
          ]);
        }}
      >
        <Section title="Startup">
          <div className="flex flex-col gap-1.5">
            <span className="text-muted">{spec.image ? "Custom image" : "Version"}</span>
            {spec.image ? (
              <p className="font-mono text-[12px] break-all select-text">{spec.image}</p>
            ) : (
              <Button
                className="font-mono text-[12px]"
                aria-label={`Change version from ${version || "the default"}`}
                onClick={() => setPicking(true)}
              >
                {version || "default"}
                <ChevronDown size={14} aria-hidden className="ml-auto text-muted" />
              </Button>
            )}
          </div>
          <TextArea
            label="Extra arguments"
            hint={`Passed to ${kinds[spec.kind].label} at startup, one per line.`}
            placeholder={examples[spec.kind]}
            value={args}
            onChange={setArgs}
          />
          <TextArea
            label="Environment variables"
            hint="One per line."
            placeholder="NAME=value"
            problem={parsed.problem}
            value={env}
            onChange={setEnv}
          />
          <Button type="submit" variant="primary" busy={save.pending} disabled={!changed}>
            {running ? "Save and restart node" : "Save"}
          </Button>
          <p className="text-muted">
            The node keeps its data. An older version may refuse to open data written by a newer
            one.
          </p>
        </Section>
      </form>
      {spec.kind !== "bitcoind" && (
        <Section title="Remove node">
          <Button variant="danger" icon={Trash2} onClick={() => setRemoving(true)}>
            Remove {spec.name}
          </Button>
        </Section>
      )}
      {picking && (
        <VersionDialog
          kind={spec.kind}
          current={version}
          onPick={setVersion}
          onClose={() => setPicking(false)}
        />
      )}
      {removing && (
        <RemoveNodeDialog network={network} node={spec.name} onClose={() => setRemoving(false)} />
      )}
    </>
  );
}
