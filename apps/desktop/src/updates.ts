import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./api";
import { usePreferences } from "./preferences";
import { useAction } from "./store";

/** Under "versions", so that neither actions nor refreshing ask the internet again. */
const newerVersion = ["versions", "boltyard"];

/**
 * The latest version, if it is newer than this one. Asks once when the app opens, unless that is
 * turned off. Without internet access it stays silent, because nobody asked.
 */
export function useNewerVersion() {
  const [{ checkUpdates }] = usePreferences();
  const { data } = useQuery({
    queryKey: newerVersion,
    queryFn: api.checkForUpdates,
    enabled: checkUpdates,
    staleTime: Infinity,
    gcTime: Infinity,
    retryOnMount: false,
    refetchOnWindowFocus: false,
  });
  return data;
}

/** Asks for a newer version now, and reports when that fails. */
export function useCheckForUpdates() {
  const client = useQueryClient();
  const { pending, run } = useAction(api.checkForUpdates);
  return {
    pending,
    run: () => run([], (latest) => client.setQueryData(newerVersion, latest)),
  };
}
