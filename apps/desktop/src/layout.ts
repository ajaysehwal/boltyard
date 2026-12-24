import { useSyncExternalStore } from "react";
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

/** For a deleted network, so that a new one with its name starts fresh. */
export const forgetLayout = (network: string) =>
  keys.forEach((key) => localStorage.removeItem(key(network)));
