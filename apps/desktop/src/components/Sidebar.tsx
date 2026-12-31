import {
  FileInput,
  LoaderCircle,
  Plus,
  ScrollText,
  Settings as SettingsIcon,
  TriangleAlert,
} from "lucide-react";
import type { NetworkSummary } from "../bindings/NetworkSummary";
import { version } from "../changelog";
import type { Position } from "../graph";
import { usePreferences } from "../preferences";
import type { Change } from "../store";
import { IconButton, isMac, StatusDot } from "../ui";
import { useNewerVersion } from "../updates";

interface Props {
  networks: NetworkSummary[];
  selected?: string;
  settings: boolean;
  /** The network whose menu is open. */
  menu?: string;
  /** What a network is in the middle of, if anything. */
  change: (name: string) => Change | undefined;
  onSelect: (name: string) => void;
  onMenu: (name: string, at: Position) => void;
  onCreate: () => void;
  onImport: () => void;
  onSettings: () => void;
  onChangelog: () => void;
}

const item = (selected: boolean) =>
  `flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-left ${selected ? "bg-hover font-medium" : "text-muted hover:bg-hover/60 hover:text-text"}`;

export function Sidebar({
  networks,
  selected,
  settings,
  menu,
  change,
  onSelect,
  onMenu,
  onCreate,
  onImport,
  onSettings,
  onChangelog,
}: Props) {
  const [{ sidebar }] = usePreferences();
  const newer = useNewerVersion();
  return (
    // The content keeps its width while the outer box closes, so nothing reflows as it slides.
    <nav
      aria-label="Main"
      inert={!sidebar}
      className={`shrink-0 overflow-hidden bg-surface transition-[width] duration-200 ${sidebar ? "w-56" : "w-0"}`}
    >
      <div className="flex h-full w-56 flex-col border-r border-line">
        {/* Leaves room for the macOS window buttons, which sit on top of the page. */}
        <div data-tauri-drag-region className={`shrink-0 ${isMac ? "h-12" : "h-2"}`} />
        <div className="flex items-center justify-between pr-2 pb-1 pl-4.5">
          <h1 className="font-semibold">Networks</h1>
          <span className="flex">
            <IconButton
              icon={FileInput}
              label="Import a network from Boltyard or Polar"
              onClick={onImport}
            />
            <IconButton icon={Plus} label="New network" onClick={onCreate} />
          </span>
        </div>
        <ul className="flex flex-1 flex-col gap-0.5 overflow-y-auto px-2">
          {networks.map((n) => {
            const current = !settings && n.name === selected;
            const changing = change(n.name);
            return (
              <li key={n.name}>
                <button
                  type="button"
                  aria-current={current}
                  onClick={() => onSelect(n.name)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    // The keyboard opens it without a position.
                    const box = e.currentTarget.getBoundingClientRect();
                    onMenu(
                      n.name,
                      e.clientX || e.clientY
                        ? { x: e.clientX, y: e.clientY }
                        : { x: box.left + 24, y: box.bottom },
                    );
                  }}
                  className={`${item(current)} ${menu === n.name ? "ring-1 ring-line-strong ring-inset" : ""}`}
                >
                  {changing ? (
                    <LoaderCircle
                      size={12}
                      role="img"
                      aria-label={changing}
                      className="-mx-0.5 shrink-0 animate-spin text-accent"
                    />
                  ) : n.error ? (
                    <TriangleAlert
                      size={12}
                      role="img"
                      aria-label="Cannot be read"
                      className="-mx-0.5 shrink-0 text-danger"
                    />
                  ) : (
                    <StatusDot
                      status={
                        n.running === 0
                          ? "stopped"
                          : n.running < n.nodes
                            ? "partly running"
                            : "running"
                      }
                    />
                  )}
                  <span className="flex-1 truncate">{n.name}</span>
                  {!n.error && (
                    <span
                      title={`${n.running ? `${n.running} of ` : ""}${n.nodes} nodes${n.running ? " running" : ""}`}
                      className="text-muted tabular-nums"
                    >
                      {n.nodes}
                    </span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
        <div className="flex flex-col gap-0.5 border-t border-line p-2">
          <button type="button" onClick={onChangelog} className={item(false)}>
            <ScrollText size={15} strokeWidth={1.75} aria-hidden />
            <span className="flex-1">What's new</span>
            <span className="tabular-nums">v{version}</span>
          </button>
          <button
            type="button"
            aria-current={settings}
            onClick={onSettings}
            className={item(settings)}
          >
            <SettingsIcon size={15} strokeWidth={1.75} aria-hidden />
            <span className="flex-1">Settings</span>
            {newer && (
              <span title={`Version ${newer} is available`} className="font-medium text-accent">
                Update
              </span>
            )}
          </button>
        </div>
      </div>
    </nav>
  );
}
