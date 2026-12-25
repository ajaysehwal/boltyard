import { useSyncExternalStore } from "react";
import type { Imported } from "./bindings/Imported";
import type { Position } from "./graph";

/** Where the canvas of a network keeps the positions of its nodes and the ends of its channels. */
export const layoutKey = (network: string) => `layout/${network}`;
export const endsKey = (network: string) => `ends/${network}`;
const keys = [layoutKey, endsKey];

let restored = 0;
const watchers = new Set<() => void>();

/** Changes when a canvas has to be drawn anew, because its layout was replaced. */
export const useRestoredLayouts = () =>
  useSyncExternalStore(
    (watcher) => {
      watchers.add(watcher);
      return () => watchers.delete(watcher);
    },
    () => restored,
  );

/** The layout of a network as text, to be saved with a snapshot. */
export const packLayout = (network: string) =>
  JSON.stringify(keys.map((key) => localStorage.getItem(key(network))));

/** Decides where the nodes of a new network go, before its canvas is drawn for the first time. */
export function placeNodes(network: string, positions: Record<string, Position>) {
  // An earlier network with this name may have been deleted from the command line.
  forgetLayout(network);
  localStorage.setItem(layoutKey(network), JSON.stringify(positions));
}

/** Puts back what `packLayout` returned. */
export function unpackLayout(network: string, packed: string) {
  const values = JSON.parse(packed) as (string | null)[];
  keys.forEach((key, i) => {
    const value = values[i];
    if (value) localStorage.setItem(key(network), value);
    else localStorage.removeItem(key(network));
  });
  restored++;
  for (const watcher of watchers) watcher();
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Whether an entry can be drawn, for each of the keys. */
const drawable = [
  (at: Record<string, unknown>) =>
    [at.x, at.y].every((v) => typeof v === "number" && Math.abs(v) < 1e6),
  (ends: Record<string, unknown>) =>
    [ends.from, ends.to].every((side) => side === "left" || side === "right"),
];

/**
 * A layout from a file, which can contain anything, without what could break the canvas. Nothing if
 * it is not a layout at all.
 */
export function checkLayout(packed: string): string | undefined {
  try {
    const values = JSON.parse(packed) as unknown;
    if (!Array.isArray(values)) return undefined;
    const checked = drawable.map((fits, i) => {
      const entries: unknown = JSON.parse(values[i] ?? "{}");
      if (!isRecord(entries)) return null;
      const kept = Object.entries(entries).filter(([, v]) => isRecord(v) && fits(v));
      return JSON.stringify(Object.fromEntries(kept));
    });
    return JSON.stringify(checked);
  } catch {
    return undefined;
  }
}

/** Polar's cards are smaller than the ones here, so its nodes have to move apart. */
const POLAR_SCALE = 1.6;

/** Arranges an imported network the way it was in the program that exported it. */
export function placeImported({ name, layout, positions }: Imported) {
  const checked = layout && checkLayout(layout);
  if (checked) return unpackLayout(name, checked);
  const scale = (value: number) => Math.round(Math.min(Math.max(value, -1e5), 1e5) * POLAR_SCALE);
  const places = Object.entries(positions).flatMap(([node, at]) =>
    at ? [[node, { x: scale(at[0]), y: scale(at[1]) }] as const] : [],
  );
  placeNodes(name, Object.fromEntries(places));
}

/** For a deleted network, so that a new one with its name starts fresh. */
export const forgetLayout = (network: string) =>
  keys.forEach((key) => localStorage.removeItem(key(network)));
