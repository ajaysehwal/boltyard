import { createContext, type ReactNode, useContext, useEffect, useMemo } from "react";
import { useStored } from "./store";

export const themes = ["system", "light", "dark"] as const;
export const accents = ["blue", "violet", "teal", "orange", "pink"] as const;

const defaults = {
  theme: "system" as (typeof themes)[number],
  accent: "blue" as (typeof accents)[number],
  grid: true,
  /** Whether every channel on the canvas shows its capacity. */
  amounts: false,
  sidebar: true,
  panelWidth: 380,
  dockHeight: 280,
  mineBlocks: 1,
  depositSat: 10_000_000,
  channelSat: 1_000_000,
  invoiceSat: 50_000,
  /** Whether to ask GitHub for a newer version when the app opens. */
  checkUpdates: true,
  /** The newer version that was put off, so that it is not announced again. */
  skippedUpdate: "",
};

export type Preferences = typeof defaults;
type Update = (changes: Partial<Preferences>) => void;

const Context = createContext<[Preferences, Update]>([defaults, () => {}]);

/** How this person likes the app. Anything about a network belongs to the engine instead. */
export const usePreferences = () => useContext(Context);

export function PreferencesProvider({ children }: { children: ReactNode }) {
  const [stored, setStored] = useStored<Partial<Preferences>>("preferences", {});
  const value = useMemo<[Preferences, Update]>(
    // Defaults first, so preferences added in a later version have a value.
    () => [{ ...defaults, ...stored }, (changes) => setStored((all) => ({ ...all, ...changes }))],
    [stored, setStored],
  );
  const { theme, accent } = value[0];
  useEffect(() => {
    Object.assign(document.documentElement.dataset, { theme, accent });
  }, [theme, accent]);
  return <Context value={value}>{children}</Context>;
}
