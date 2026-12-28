import { ChevronDown, Trash2 } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { Chain } from "../bindings/Chain";
import type { NodeSpec } from "../bindings/NodeSpec";
import { formatEnv, formatLines, parseEnv, parseLines } from "../config";
import { useAction, useDefaultCommand, useSpec } from "../store";
import { Button, kinds, Section, TextArea } from "../ui";
import { RemoveNodeDialog } from "./Dialogs";
import { StartupCommand } from "./StartupCommand";
import { VersionDialog } from "./VersionDialog";

export function Config({
  network,
  node,
  running,
}: {
  network: string;
  node: string;
  running: boolean;
}) {
  const { chain = "regtest", node: nodes } = useSpec(network).data ?? {};
  const spec = nodes?.find((n) => n.name === node);
  return spec ? (
    <Loaded key={node} network={network} chain={chain} spec={spec} running={running} />
  ) : null;
}

interface LoadedProps {
  network: string;
  spec: NodeSpec;
  running: boolean;
}

function Loaded({ chain, ...props }: LoadedProps & { chain: Chain }) {
  const original = useDefaultCommand(props.spec.kind, chain).data;
  const [problem, setProblem] = useState<string>();
  // Remounting on a new saved value resets the form to what is really on disk. The problem stays,
  // because a node can refuse what was just saved.
  return original ? (
    <Editor
      key={JSON.stringify(props.spec)}
      {...props}
      original={original}
      problem={problem}
      onProblem={setProblem}
    />
  ) : null;
}

function Editor({
  network,
  spec,
  running,
  original,
  problem,
  onProblem,
}: LoadedProps & {
  original: string;
  problem?: string;
  onProblem: (problem?: string) => void;
}) {
  const [version, setVersion] = useState(spec.version ?? "");
  const saved = spec.command ?? original;
  const [command, setCommand] = useState(saved);
  const [args, setArgs] = useState(formatLines(spec.args));
  const [env, setEnv] = useState(formatEnv(spec.env));
  const [picking, setPicking] = useState(false);
  const [removing, setRemoving] = useState(false);
  // One that refused its last command has stopped, and is meant to run.
  const starts = running || !!problem;
  const save = useAction(async (node: NodeSpec) => {
    onProblem();
    try {
      await api.configureNode(network, node);
      if (starts) await api.startNode(network, node.name);
    } catch (error) {
      onProblem(String(error));
      throw error;
    }
  }, `${spec.name} updated`);
  const parsed = parseEnv(env);
  const changed =
    version !== (spec.version ?? "") ||
    command !== saved ||
    args !== formatLines(spec.args) ||
    env !== formatEnv(spec.env);
  return (
    <>
      <form
        className="border-b border-line"
        onSubmit={(e) => {
          e.preventDefault();
          save.run([
            {
              ...spec,
              ...(version && { version }),
              command,
              args: parseLines(args),
              env: parsed.env,
            },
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
          <StartupCommand
            node={spec.name}
            original={original}
            problem={problem}
            value={command}
            onChange={setCommand}
          />
          {(spec.tor || spec.lnc) && (
            <p className="text-muted">
              Boltyard adds the options for{" "}
              {spec.tor && spec.lnc
                ? "Tor and Lightning Node Connect"
                : spec.tor
                  ? "Tor"
                  : "Lightning Node Connect"}{" "}
              to this command.
            </p>
          )}
          {!!spec.args?.length && (
            <TextArea
              label="Extra arguments"
              hint={`Added to the command of ${kinds[spec.kind].label}, one per line.`}
              value={args}
              onChange={setArgs}
            />
          )}
          <TextArea
            label="Environment variables"
            hint="One per line."
            placeholder="NAME=value"
            problem={parsed.problem}
            value={env}
            onChange={setEnv}
          />
          <Button type="submit" variant="primary" busy={save.pending} disabled={!changed}>
            {running ? "Save and restart node" : starts ? "Save and start node" : "Save"}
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
