import {
  skipToken,
  useMutation,
  useMutationState,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { X } from "lucide-react";
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { api, onEvent } from "./api";
import type { NetworkState } from "./bindings/NetworkState";
import type { NodeState } from "./bindings/NodeState";
import type { NodeKind } from "./bindings/NodeKind";
import type { PlannedChannel } from "./bindings/PlannedChannel";
import type { SetupProgress } from "./bindings/SetupProgress";
import { addEvents, type EventLog, noEvents } from "./events";
import { packLayout, unpackLayout } from "./layout";
import { type Ends, links, type Opening } from "./graph";
import { portName } from "./ports";

interface Toast {
  id: number;
  text: string;
  error: boolean;
}

/** Errors, and other messages that `stay`, are shown until dismissed. */
type ShowToast = (text: string, error?: boolean, stay?: boolean) => void;
const ToastContext = createContext<ShowToast>(() => {});
export const useToast = () => useContext(ToastContext);

let nextToast = 0;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const dismiss = useCallback(
    (id: number) => setToasts((all) => all.filter((t) => t.id !== id)),
    [],
  );
  const show = useCallback(
    (text: string, error = false, stay = error) => {
      const id = nextToast++;
      setToasts((all) => [...all.slice(-3), { id, text, error }]);
      // Errors are often long and worth copying.
      if (!stay) setTimeout(() => dismiss(id), 3500);
    },
    [dismiss],
  );
  return (
    <ToastContext value={show}>
      {children}
      <div role="status" className="fixed right-4 bottom-4 z-50 flex w-90 flex-col gap-2">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`flex items-start gap-1 rounded-lg border bg-raised py-1.5 pr-1.5 pl-3.5 text-[13px] shadow-lg ${t.error ? "border-danger/60" : "border-line"}`}
          >
            <p className="max-h-48 min-w-0 flex-1 overflow-auto py-1 break-words whitespace-pre-wrap select-text">
              {t.text}
            </p>
            <button
              type="button"
              aria-label="Dismiss"
              title="Dismiss"
              onClick={() => dismiss(t.id)}
              className="grid size-7 shrink-0 place-items-center rounded-md text-muted hover:bg-hover hover:text-text"
            >
              <X size={15} aria-hidden />
            </button>
          </div>
        ))}
      </div>
    </ToastContext>
  );
}

export const useNetworks = () =>
  useQuery({ queryKey: ["networks"], queryFn: api.list, refetchInterval: 5000 });

export const useNetwork = (name: string) =>
  useQuery({ queryKey: ["network", name], queryFn: () => api.state(name), refetchInterval: 2000 });

/** Polls quickly, because nodes report what they passed on with a delay. */
export const usePayments = (network: string, enabled: boolean) =>
  useQuery({
    queryKey: ["payments", network],
    queryFn: () => api.payments(network),
    enabled,
    refetchInterval: 2000,
  });

/** Only while they are shown. The engine goes on counting in the meantime. */
export const useStatistics = (network: string, enabled: boolean) =>
  useQuery({
    queryKey: ["statistics", network],
    queryFn: () => api.statistics(network),
    enabled,
    refetchInterval: (query) => (query.state.data ? 2000 : 500),
  });

/** Only while they are shown. The engine goes on recording in the meantime. */
export const useEvents = (network: string, enabled: boolean) =>
  useQuery({
    queryKey: ["events", network],
    queryFn: async ({ client, queryKey }) => {
      const before = client.getQueryData<EventLog>(queryKey) ?? noEvents;
      return addEvents(before, await api.events(network, [before.epoch, before.revision]));
    },
    enabled,
    refetchInterval: 400,
    // There can be thousands, and what did not change is the same already.
    structuralSharing: false,
  });

export const useImages = () => useQuery({ queryKey: ["images"], queryFn: api.images });

export const useDefaultCommand = (kind: NodeKind) =>
  useQuery({
    queryKey: ["default-command", kind],
    queryFn: () => api.defaultCommand(kind),
    staleTime: Infinity,
  });

export const useSpec = (network: string) =>
  useQuery({ queryKey: ["spec", network], queryFn: () => api.spec(network) });

/** Asks again when a port of the node has moved. */
export const useConnectInfo = (network: string, { name, ports }: NodeState) =>
  useQuery({
    queryKey: ["connect", network, name, ports],
    queryFn: () => api.connectInfo(network, name),
  });

/** The folder with the keys of a node. Saves them again each time, in case they have changed. */
export const useSavedKeys = (network: string, node: string, enabled: boolean) =>
  useQuery({
    queryKey: ["keys", network, node],
    queryFn: () => api.saveKeys(network, node),
    enabled,
    gcTime: 0,
  });

/** Polls while the tunnel is opening, because its address takes a while to work. */
export const useTunnel = (network: string, node: string, enabled: boolean) =>
  useQuery({
    queryKey: ["tunnel", network, node],
    queryFn: () => api.tunnel(network, node),
    enabled,
    refetchInterval: (query) => (query.state.data ? false : 2000),
  });

/** Polls while the address is being published, which takes Tor a while. */
export const useTor = (network: string, node: string, enabled: boolean) =>
  useQuery({
    queryKey: ["tor", network, node],
    queryFn: () => api.tor(network, node),
    enabled,
    refetchInterval: (query) => (query.state.data ? false : 2000),
  });

/** Polls, because nothing else tells when an app has used its phrase. */
export const useLncSessions = (network: string, node: string, enabled: boolean) =>
  useQuery({
    queryKey: ["lnc", network, node],
    queryFn: () => api.lncSessions(network, node),
    enabled,
    refetchInterval: 3000,
  });

/** Polls, because nothing else tells when a payment has arrived. */
export const useHoldInvoices = (network: string, node: string) =>
  useQuery({
    queryKey: ["hold", network, node],
    queryFn: () => api.holdInvoices(network, node),
    refetchInterval: 2000,
  });

/** What an offer asks for, as `node` reads it. Pass an empty text for none. */
export const useOffer = (network: string, node: string, bolt12: string) =>
  useQuery({
    queryKey: ["offer", network, node, bolt12],
    queryFn: () => api.decodeOffer(network, node, bolt12),
    enabled: !!bolt12,
    // An offer never changes, and a wrong one stays wrong.
    staleTime: Infinity,
    retry: false,
  });

export const useSnapshots = (network: string) =>
  useQuery({ queryKey: ["snapshots", network], queryFn: () => api.snapshots(network) });

export const useVersions = (kind: NodeKind) =>
  useQuery({
    queryKey: ["versions", kind],
    queryFn: () => api.availableVersions(kind),
    staleTime: 600_000,
    retry: false,
  });

export function useCopy() {
  const toast = useToast();
  return (label: string, value: string) =>
    navigator.clipboard.writeText(value).then(
      () => toast(`${label} copied`),
      (e) => toast(String(e), true),
    );
}

/** Refetches as soon as the engine reports a change, so polling is only a safety net. */
export function useEngineEvents() {
  const client = useQueryClient();
  const toast = useToast();
  useEffect(() => {
    const stop = onEvent(({ network, node, moved_ports }) => {
      if (moved_ports.length) {
        const ports = moved_ports
          .map((p) => `${portName(p.container)} from ${p.from} to ${p.to}`)
          .join(", ");
        toast(
          `Another program uses a port of ${node}, so it moved: ${ports}. Update saved addresses.`,
          false,
          true,
        );
      }
      client.invalidateQueries({ queryKey: ["networks"] });
      client.invalidateQueries({ queryKey: ["network", network] });
    });
    return () => void stop.then((unlisten) => unlisten());
  }, [client, toast]);
}

/** Runs an engine call, then refreshes everything and reports the outcome. */
export function useAction<Args extends unknown[], Result>(
  call: (...args: Args) => Promise<Result>,
  success?: string | ((result: Result) => string),
  key?: string[],
) {
  const client = useQueryClient();
  const toast = useToast();
  const { mutate, isPending } = useMutation({
    mutationKey: key,
    mutationFn: (args: Args) => call(...args),
    onSuccess: (result) => {
      if (success) toast(typeof success === "string" ? success : success(result));
    },
    onError: (error) => toast(String(error), true),
    // Published versions come from the internet and no action here changes them.
    onSettled: () => client.invalidateQueries({ predicate: (q) => q.queryKey[0] !== "versions" }),
  });
  return useMemo(
    () => ({
      pending: isPending,
      run: (args: Args, then?: (result: Result) => void) => mutate(args, { onSuccess: then }),
    }),
    [mutate, isPending],
  );
}

/** Long enough to see that something happened when everything loads at once. */
const REFRESH_MS = 400;

/**
 * Asks for everything on screen again, without waiting for the next poll. Only what differs is
 * drawn again, so selections, open terminals, unsaved input and the canvas stay as they are.
 */
export function useRefresh() {
  const client = useQueryClient();
  const toast = useToast();
  const { mutate, isPending } = useMutation({
    mutationFn: () =>
      Promise.all([
        client.invalidateQueries(
          // A draft is being edited in a dialog, and published versions come from the internet.
          { predicate: (q) => q.queryKey[0] !== "versions" && q.queryKey[0] !== "draft" },
          { throwOnError: true },
        ),
        new Promise((done) => setTimeout(done, REFRESH_MS)),
      ]),
    onError: (error) => toast(String(error), true),
  });
  return { pending: isPending, run: mutate };
}

const OPEN_CHANNEL = ["open-channel"];

export function useOpenChannel() {
  const client = useQueryClient();
  const { pending, run } = useAction(
    (network: string, from: string, to: string, sats: number, _others: string[], _ends?: Ends) =>
      api
        .openChannel(network, from, to, sats)
        .then((c) => ({ name: `${from} → ${to}`, outpoint: c.funding_outpoint })),
    (channel) => `Channel ${channel.name} is ready`,
    OPEN_CHANNEL,
  );
  return {
    pending,
    run: (network: string, from: string, to: string, sats: number, ends?: Ends) => {
      const state = client.getQueryData<NetworkState>(["network", network]);
      const others = state ? links(state).flatMap((l) => l.channel.funding_outpoint ?? []) : [];
      run([network, from, to, sats, others, ends]);
    },
  };
}

const CLOSE_CHANNEL = ["close-channel"];

export const useCloseChannel = () =>
  useAction(
    (network: string, from: string, to: string, outpoint: string, force: boolean) =>
      api
        .closeChannel(network, from, outpoint, force)
        .then(() =>
          force
            ? `Channel ${from} → ${to} is closing. Mine blocks to unlock the money of ${from}.`
            : `Channel ${from} → ${to} closed`,
        ),
    (message) => message,
    CLOSE_CHANNEL,
  );

/** The funding outputs of the channels being closed in a network, wherever that began. */
export function useClosing(network: string): string[] {
  const pending = useMutationState({
    filters: { mutationKey: CLOSE_CHANNEL, status: "pending" },
    select: ({ state }) => state.variables as [string, string, string, string],
  });
  return useMemo(
    () => pending.flatMap(([n, , , outpoint]) => (n === network ? [outpoint] : [])),
    [pending, network],
  );
}

/** The channels being opened in a network or opened just now, wherever that began. */
export function useOpening(network: string): Opening[] {
  const all = useMutationState({
    filters: { mutationKey: OPEN_CHANNEL },
    select: ({ state }) => ({
      status: state.status,
      args: state.variables as [string, string, string, number, string[], Ends?],
      outpoint: (state.data as { outpoint: string | null } | undefined)?.outpoint,
    }),
  });
  return useMemo(() => {
    const done = all.flatMap(({ status, outpoint }) =>
      status === "success" && outpoint ? [outpoint] : [],
    );
    // One that is done can appear on the canvas a moment later, and needs its sides then.
    return all.flatMap(({ status, outpoint, args: [n, from, to, capacity, others, ends] }) =>
      n === network && (status === "pending" || (status === "success" && outpoint))
        ? {
            from,
            to,
            capacity,
            ends,
            others: [...others, ...done],
            outpoint: outpoint ?? undefined,
          }
        : [],
    );
  }, [all, network]);
}

export type Change =
  | "building"
  | "starting"
  | "stopping"
  | "restarting"
  | "saving"
  | "restoring"
  | "exporting"
  | "duplicating";

const named = (call: (network: string) => Promise<void>) => (network: string) =>
  call(network).then(() => network);
const restart = async (network: string) => {
  await api.down(network);
  await api.up(network);
};

const save = (network: string, name: string) =>
  api.saveSnapshot(network, name, packLayout(network));
const restore = async (network: string, name: string, saveFirst?: string) => {
  if (saveFirst) await save(network, saveFirst);
  const layout = await api.restoreSnapshot(network, name);
  if (layout) unpackLayout(network, layout);
  return `${network} is back to ${name}`;
};

const exportTo = (network: string) => api.export(network, packLayout(network)).then(() => network);
const duplicate = async (network: string, name: string) => {
  const layout = packLayout(network);
  await api.duplicate(network, name);
  unpackLayout(name, layout);
  return `${name} is a copy of ${network}`;
};

const setupKey = (network: string) => ["setup", network];

/** How far a network is that is being built. Only `usePower().build` writes it. */
export const useSetup = (network: string) =>
  useQuery<SetupProgress>({ queryKey: setupKey(network), queryFn: skipToken }).data;

/** Builds, starts, stops, saves and copies networks. Every part of the app sees what is in progress, wherever it began. */
export function usePower() {
  const client = useQueryClient();
  const build = async (network: string, channels: PlannedChannel[]) => {
    const show = (progress: SetupProgress) => client.setQueryData(setupKey(network), progress);
    show({ step: "starting" });
    await api.setUp(network, channels, show);
    return network;
  };
  const pending = useMutationState({
    filters: { mutationKey: ["power"], status: "pending" },
    select: ({ options, state }) => ({
      change: options.mutationKey![1] as Change,
      network: (state.variables as [string])[0],
    }),
  });
  return {
    build: useAction(build, (n) => `${n} is ready`, ["power", "building" satisfies Change]),
    up: useAction(named(api.up), (n) => `${n} is ready`, ["power", "starting" satisfies Change]),
    down: useAction(named(api.down), (n) => `${n} stopped`, ["power", "stopping" satisfies Change]),
    restart: useAction(named(restart), (n) => `${n} restarted`, [
      "power",
      "restarting" satisfies Change,
    ]),
    save: useAction(save, ({ name }) => `${name} saved`, ["power", "saving" satisfies Change]),
    restore: useAction(restore, (text) => text, ["power", "restoring" satisfies Change]),
    export: useAction(exportTo, (n) => `${n} exported`, ["power", "exporting" satisfies Change]),
    duplicate: useAction(duplicate, (text) => text, ["power", "duplicating" satisfies Change]),
    /** What a network is in the middle of, if anything. */
    change: (network: string) => pending.find((p) => p.network === network)?.change,
  };
}

/** State that survives restarts. Falls back to the default when the stored value is unreadable. */
export function useStored<T>(key: string, initial: T) {
  const [value, setValue] = useState<T>(() => {
    try {
      return JSON.parse(localStorage.getItem(key) ?? "") as T;
    } catch {
      return initial;
    }
  });
  useEffect(() => localStorage.setItem(key, JSON.stringify(value)), [key, value]);
  return [value, setValue] as const;
}
