import { Plus, Settings as SettingsIcon } from "lucide-react";
import type { NetworkSummary } from "../bindings/NetworkSummary";
import { usePreferences } from "../preferences";
import { IconButton, StatusDot } from "../ui";

interface Props {
  networks: NetworkSummary[];
  selected?: string;
  settings: boolean;
  onSelect: (name: string) => void;
  onCreate: () => void;
  onSettings: () => void;
}

const item = (selected: boolean) =>
  `flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-left ${selected ? "bg-hover font-medium" : "text-muted hover:bg-hover/60 hover:text-text"}`;

export function Sidebar({ networks, selected, settings, onSelect, onCreate, onSettings }: Props) {
  const [{ sidebar }] = usePreferences();
  return (
    // The content keeps its width while the outer box closes, so nothing reflows as it slides.
    <nav aria-label="Main" inert={!sidebar} className={`shrink-0 overflow-hidden bg-surface transition-[width] duration-200 ${sidebar ? "w-56" : "w-0"}`}>
      <div className="flex h-full w-56 flex-col border-r border-line">
        {/* Leaves room for the macOS window buttons, which sit on top of the page. */}
        <div data-tauri-drag-region className="h-12 shrink-0" />
        <div className="flex items-center justify-between pr-2 pb-1 pl-4.5">
          <h1 className="font-semibold">Networks</h1>
          <IconButton icon={Plus} label="New network" onClick={onCreate} />
        </div>
        <ul className="flex flex-1 flex-col gap-0.5 overflow-y-auto px-2">
          {networks.map((n) => {
            const current = !settings && n.name === selected;
            return (
              <li key={n.name}>
                <button type="button" aria-current={current} onClick={() => onSelect(n.name)} className={item(current)}>
                  <StatusDot status={n.running === 0 ? "stopped" : n.running < n.nodes ? "starting" : "running"} />
                  <span className="flex-1 truncate">{n.name}</span>
                  <span title={`${n.nodes} nodes`} className="text-muted tabular-nums">{n.nodes}</span>
                </button>
              </li>
            );
          })}
        </ul>
        <div className="border-t border-line p-2">
          <button type="button" aria-current={settings} onClick={onSettings} className={item(settings)}>
            <SettingsIcon size={15} strokeWidth={1.75} aria-hidden />
            Settings
          </button>
        </div>
      </div>
    </nav>
  );
}
