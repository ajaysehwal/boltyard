import { Maximize2 } from "lucide-react";
import { useId, useState } from "react";
import { compare } from "../compare";
import { Button, control, Dialog, IconButton } from "../ui";

interface CommandProps {
  value: string;
  onChange: (command: string) => void;
}

/** The whole command a node starts with, one option per line. */
export function StartupCommand({
  node,
  original,
  problem,
  ...props
}: CommandProps & { node: string; original: string; problem?: string }) {
  const { value, onChange } = props;
  const id = useId();
  const [large, setLarge] = useState(false);
  const [comparing, setComparing] = useState(false);
  const edited = value !== original;
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between">
        <label htmlFor={id} className="text-muted">
          Startup command
        </label>
        <IconButton
          icon={Maximize2}
          label="Open in a large window"
          onClick={() => setLarge(true)}
        />
      </div>
      <CommandText {...props} id={id} />
      <p className="text-muted">
        Delete a line to turn that option off.
        {original.includes("{{backendName}}") && (
          <>
            {" "}
            <Variable name="name" /> is this node, and <Variable name="backendName" /> is Bitcoin
            Core.
          </>
        )}
      </p>
      {problem && (
        <p
          role="alert"
          className="max-h-60 overflow-y-auto break-words whitespace-pre-wrap text-danger select-text"
        >
          {problem}
        </p>
      )}
      {edited && (
        <div className="flex gap-2 pt-1">
          <Button aria-expanded={comparing} onClick={() => setComparing(!comparing)}>
            {comparing ? "Hide changes" : "Show changes"}
          </Button>
          <Button onClick={() => onChange(original)}>Reset to default</Button>
        </div>
      )}
      {edited && comparing && <Changes before={original} after={value} />}
      {large && (
        <Dialog title={`${node} · Startup command`} size="large" onClose={() => setLarge(false)}>
          <div className="max-h-[70vh] overflow-y-auto p-5">
            <CommandText {...props} rows={24} />
          </div>
          <footer className="flex justify-end border-t border-line px-5 py-3">
            <Button variant="primary" onClick={() => setLarge(false)}>
              Done
            </Button>
          </footer>
        </Dialog>
      )}
    </div>
  );
}

const Variable = ({ name }: { name: string }) => (
  <code className="font-mono text-[12px] select-text">{`{{${name}}}`}</code>
);

function CommandText({
  id,
  value,
  onChange,
  rows = 8,
}: CommandProps & { id?: string; rows?: number }) {
  return (
    <textarea
      data-first
      id={id}
      aria-label={id ? undefined : "Startup command"}
      rows={Math.max(rows, value.split("\n").length)}
      wrap="off"
      spellCheck={false}
      autoCapitalize="off"
      autoCorrect="off"
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className={`${control} block h-auto resize-none overflow-x-auto overflow-y-hidden py-2 font-mono text-[12px] leading-5 [font-variant-ligatures:none]`}
    />
  );
}

const marks = { " ": "text-muted", "-": "bg-danger/10 text-danger", "+": "bg-ok/10 text-ok" };

function Changes({ before, after }: { before: string; after: string }) {
  return (
    <pre
      aria-label="Changes"
      className="mt-1 overflow-x-auto rounded-md border border-line py-2 font-mono text-[12px] leading-5 [font-variant-ligatures:none] select-text"
    >
      {compare(before, after).map(({ sign, text }, index) => (
        // Lines have no identity of their own.
        <div key={index} className={`w-max min-w-full px-2.5 ${marks[sign]}`}>
          {sign} {text}
        </div>
      ))}
    </pre>
  );
}
