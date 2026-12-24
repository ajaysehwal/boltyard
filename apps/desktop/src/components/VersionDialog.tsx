import { Command } from "cmdk";
import { Check } from "lucide-react";
import { type ReactNode, useState } from "react";
import type { NodeKind } from "../bindings/NodeKind";
import { useVersions } from "../store";
import { Dialog, kinds } from "../ui";

interface Props {
  kind: NodeKind;
  current: string;
  onPick: (version: string) => void;
  onClose: () => void;
  children?: ReactNode;
}

/** Picks an image tag. Any tag can be typed, since the published list only goes back so far. */
export function VersionDialog({ kind, current, onPick, onClose, children }: Props) {
  const versions = useVersions(kind);
  const [search, setSearch] = useState("");
  const typed = search.trim();
  const known = versions.data ?? [];
  const pick = (version: string) => {
    onClose();
    if (version !== current) onPick(version);
  };
  const item = "flex h-9 items-center justify-between rounded-md px-3 font-mono text-[12.5px]";
  return (
    <Dialog title={`${kinds[kind].label} version`} onClose={onClose}>
      <Command label="Versions" className="flex flex-col">
        <Command.Input
          value={search}
          onValueChange={setSearch}
          placeholder="Search, or type any tag"
          className="h-11 border-b border-line bg-transparent px-5 select-text placeholder:text-muted/70 focus:outline-none"
        />
        <Command.List className="h-72 overflow-y-auto p-2">
          {versions.isPending && (
            <Command.Loading className="p-3 text-muted">
              Loading published versions…
            </Command.Loading>
          )}
          {versions.error && (
            <p className="p-3 text-muted select-text">
              Couldn't load the list. You can still type a tag. {String(versions.error)}
            </p>
          )}
          {known.map((v) => (
            <Command.Item key={v} value={v} className={item} onSelect={() => pick(v)}>
              {v}
              {v === current && <Check size={14} aria-label="Current" />}
            </Command.Item>
          ))}
          {typed && !known.includes(typed) && (
            <Command.Item
              forceMount
              value={`use ${typed}`}
              className={item}
              onSelect={() => pick(typed)}
            >
              Use “{typed}”
            </Command.Item>
          )}
        </Command.List>
      </Command>
      {children && <div className="border-t border-line px-5 py-3 text-muted">{children}</div>}
    </Dialog>
  );
}
