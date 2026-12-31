import { ChevronDown, Download, RefreshCw, RotateCcw } from "lucide-react";
import { type ReactNode, useState } from "react";
import { api } from "../api";
import type { ImageSettings } from "../bindings/ImageSettings";
import { version } from "../changelog";
import { accents, usePreferences, themes } from "../preferences";
import { useAction, useImages } from "../store";
import { Amount, Button, IconButton, KindMark, kinds, Segmented, Switch, Toolbar } from "../ui";
import { useCheckForUpdates, useNewerVersion } from "../updates";
import { VersionDialog } from "./VersionDialog";

export function Settings() {
  const [preferences, update] = usePreferences();
  const images = useImages();
  return (
    <main className="flex min-w-0 flex-1 flex-col">
      <Toolbar title="Settings" />
      <div className="flex-1 overflow-y-auto">
        <div className="mx-auto flex max-w-170 flex-col gap-9 px-6 py-8">
          <Group title="Appearance">
            <Setting label="Theme">
              <Segmented
                label="Theme"
                options={themes}
                value={preferences.theme}
                onChange={(theme) => update({ theme })}
              />
            </Setting>
            <Setting label="Accent color">
              <div role="group" aria-label="Accent color" className="flex gap-2.5">
                {accents.map((accent) => (
                  <button
                    key={accent}
                    type="button"
                    data-accent={accent}
                    aria-label={accent}
                    title={accent}
                    aria-pressed={accent === preferences.accent}
                    onClick={() => update({ accent })}
                    className="accent-swatch size-5 rounded-full ring-offset-2 ring-offset-surface aria-pressed:ring-2 aria-pressed:ring-text"
                  />
                ))}
              </div>
            </Setting>
            <Setting label="Canvas grid">
              <Switch
                label="Canvas grid"
                checked={preferences.grid}
                onChange={(grid) => update({ grid })}
              />
            </Setting>
          </Group>
          <Group
            title="New nodes"
            detail="Used for new networks and nodes. To change a node you already have, select it and open Config."
          >
            {images.data
              // LDK Server is on hold in the app. The engine still supports it.
              ?.filter((i) => i.kind !== "ldk-server")
              .map((image) => (
                <ImageRow key={image.kind} image={image} />
              ))}
          </Group>
          <Group
            title="Default amounts"
            detail="What forms start with, and how many blocks the toolbar button mines."
          >
            <div className="grid grid-cols-2 gap-4 p-4">
              <Amount
                label="Blocks to mine"
                unit="blocks"
                value={preferences.mineBlocks}
                onChange={(mineBlocks) => update({ mineBlocks })}
              />
              <Amount
                label="Deposit"
                min={1000}
                value={preferences.depositSat}
                onChange={(depositSat) => update({ depositSat })}
              />
              <Amount
                label="Channel capacity"
                min={20_000}
                value={preferences.channelSat}
                onChange={(channelSat) => update({ channelSat })}
              />
              <Amount
                label="Invoice"
                value={preferences.invoiceSat}
                onChange={(invoiceSat) => update({ invoiceSat })}
              />
            </div>
          </Group>
          <Group title="Updates">
            <Updates />
            <Setting
              label="Check when Boltyard opens"
              detail="Asks GitHub for the latest version. Nothing about you or your networks is sent."
            >
              <Switch
                label="Check when Boltyard opens"
                checked={preferences.checkUpdates}
                onChange={(checkUpdates) => update({ checkUpdates })}
              />
            </Setting>
          </Group>
        </div>
      </div>
    </main>
  );
}

function Group({
  title,
  detail,
  children,
}: {
  title: string;
  detail?: string;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3">
      <div>
        <h3 className="text-[14px] font-semibold">{title}</h3>
        {detail && <p className="text-muted">{detail}</p>}
      </div>
      <div className="divide-y divide-line rounded-xl border border-line bg-surface">
        {children}
      </div>
    </section>
  );
}

function Setting({
  label,
  detail,
  children,
}: {
  label: string;
  detail?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex min-h-14 items-center justify-between gap-4 px-4 py-2.5">
      <div>
        <p className="font-medium">{label}</p>
        {detail && <p className="text-muted">{detail}</p>}
      </div>
      {children}
    </div>
  );
}

function Updates() {
  /** Undefined until checked, null when there is nothing newer. */
  const newer = useNewerVersion();
  const check = useCheckForUpdates();
  const open = useAction(api.openDownloads);
  const detail =
    newer === undefined
      ? "Not checked for a newer version yet."
      : newer
        ? `Version ${newer} is available. Your networks stay when you install it.`
        : "This is the latest version.";
  return (
    <Setting label={`Boltyard ${version}`} detail={<span role="status">{detail}</span>}>
      {newer ? (
        <Button variant="primary" icon={Download} busy={open.pending} onClick={() => open.run([])}>
          Download
        </Button>
      ) : (
        <Button icon={RefreshCw} busy={check.pending} onClick={check.run}>
          Check for updates
        </Button>
      )}
    </Setting>
  );
}

function ImageRow({ image }: { image: ImageSettings }) {
  const { kind, repository, version, default_version } = image;
  const [picking, setPicking] = useState(false);
  const set = useAction(api.setDefaultVersion);
  const pull = useAction(api.pull, `${kinds[kind].label} ${version} is downloaded`);
  return (
    <div className="flex min-h-14 items-center gap-2 px-4 py-2.5">
      <div className="mr-auto min-w-0">
        <p className="flex items-center gap-2 font-medium">
          {kinds[kind].label}
          <KindMark kind={kind} beside />
        </p>
        <p className="truncate font-mono text-[12px] text-muted select-text">{repository}</p>
      </div>
      {version !== default_version && (
        <IconButton
          icon={RotateCcw}
          label={`Reset to ${default_version}`}
          busy={set.pending}
          onClick={() => set.run([kind, null])}
        />
      )}
      <IconButton
        icon={Download}
        label={`Download ${version}, or refresh it`}
        busy={pull.pending}
        onClick={() => pull.run([kind, version])}
      />
      <Button
        className="min-w-36 font-mono text-[12px]"
        aria-label={`Change ${kinds[kind].label} version from ${version}`}
        onClick={() => setPicking(true)}
      >
        {version}
        <ChevronDown size={14} aria-hidden className="ml-auto text-muted" />
      </Button>
      {picking && (
        <VersionDialog
          kind={kind}
          current={version}
          onPick={(v) => set.run([kind, v])}
          onClose={() => setPicking(false)}
        />
      )}
    </div>
  );
}
