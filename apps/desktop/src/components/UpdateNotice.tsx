import { Download } from "lucide-react";
import { api } from "../api";
import { usePreferences } from "../preferences";
import { useAction } from "../store";
import { Button } from "../ui";
import { useNewerVersion } from "../updates";

/** Says that a newer version is available, until it is put off. The next version is announced again. */
export function UpdateNotice() {
  const [{ skippedUpdate }, update] = usePreferences();
  const newer = useNewerVersion();
  const open = useAction(api.openDownloads);
  if (!newer || newer === skippedUpdate) return null;
  const skip = () => update({ skippedUpdate: newer });
  return (
    <section
      aria-label="Update"
      className="flex flex-col gap-3 rounded-lg border border-line bg-raised p-3.5 text-[13px] shadow-lg"
    >
      <div>
        <h2 className="font-semibold">Boltyard {newer} is available</h2>
        <p className="text-muted">Your networks stay when you install it.</p>
      </div>
      <div className="flex gap-2">
        <Button
          variant="primary"
          icon={Download}
          busy={open.pending}
          onClick={() => open.run([], skip)}
        >
          Download
        </Button>
        <Button onClick={skip}>Not now</Button>
      </div>
    </section>
  );
}
