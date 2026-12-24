import { Command } from "cmdk";

export interface Action {
  group: string;
  label: string;
  run: () => void;
}

export function Palette({ actions, onClose }: { actions: Action[]; onClose: () => void }) {
  const groups = Map.groupBy(actions, (a) => a.group);
  return (
    <Command.Dialog
      open
      onOpenChange={(open) => !open && onClose()}
      label="Commands"
      overlayClassName="fixed inset-0 bg-black/45"
      contentClassName="fixed top-[18%] left-1/2 w-130 -translate-x-1/2 overflow-hidden rounded-xl border border-line bg-surface shadow-2xl"
    >
      <Command.Input
        placeholder="Type a command…"
        className="h-11 w-full border-b border-line bg-transparent px-4 text-[14px] outline-none"
      />
      <Command.List className="max-h-80 overflow-y-auto p-1.5">
        <Command.Empty className="p-4 text-center text-muted">No matching command.</Command.Empty>
        {[...groups].map(([group, items]) => (
          <Command.Group key={group} heading={group}>
            {items.map((a) => (
              <Command.Item
                key={a.label}
                value={`${group} ${a.label}`}
                className="flex h-8 items-center rounded-md px-2.5"
                onSelect={() => {
                  onClose();
                  a.run();
                }}
              >
                {a.label}
              </Command.Item>
            ))}
          </Command.Group>
        ))}
      </Command.List>
    </Command.Dialog>
  );
}
