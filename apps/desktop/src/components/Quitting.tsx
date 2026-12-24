import { LoaderCircle } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api, onQuitting } from "../api";
import { Button } from "../ui";

/** Covers the app while its networks stop. It cannot be closed, because the app is about to go. */
export function Quitting() {
  const ref = useRef<HTMLDialogElement>(null);
  const [quitting, setQuitting] = useState<{ error: string | null }>();

  useEffect(() => {
    const stop = onQuitting((error) => setQuitting({ error }));
    return () => void stop.then((unlisten) => unlisten());
  }, []);
  useEffect(() => {
    // Opening it again would move it above any other open dialog, but throws while it is open.
    if (quitting && !ref.current?.open) ref.current?.showModal();
  }, [quitting]);

  if (!quitting) return null;
  const { error } = quitting;
  return (
    <dialog
      ref={ref}
      aria-label="Quitting"
      onCancel={(e) => e.preventDefault()}
      className="w-96 rounded-xl border border-line bg-surface p-6 text-center text-text shadow-2xl"
    >
      {!error && (
        <LoaderCircle size={22} aria-hidden className="mx-auto mb-3 animate-spin text-accent" />
      )}
      <h2 className="text-[15px] font-semibold">
        {error ? "Some nodes are still running" : "Stopping your networks"}
      </h2>
      <p
        role={error ? "alert" : "status"}
        className="mt-1.5 mb-5 text-muted break-words select-text"
      >
        {error ?? "Boltyard quits once every node has shut down cleanly."}
      </p>
      <Button onClick={() => api.quitNow()}>
        {error ? "Quit anyway" : "Quit without waiting"}
      </Button>
    </dialog>
  );
}
