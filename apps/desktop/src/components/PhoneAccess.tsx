import { Globe } from "lucide-react";
import { useState } from "react";
import { Button } from "../ui";

interface PhoneAccessProps {
  /** What gets a public address, such as "mint". */
  what: string;
  /** What strangers could do with it. */
  risk: string;
  open: boolean;
  busy: boolean;
  disabled: boolean;
  onChange: (open: boolean) => void;
}

/** Gives a helper of a node a temporary public address, after a question. */
export function PhoneAccess({ what, risk, open, busy, disabled, onChange }: PhoneAccessProps) {
  const [asking, setAsking] = useState(false);
  if (open)
    return (
      <>
        <p className="text-warn">{risk} Cloudflare can read its traffic.</p>
        <Button busy={busy} disabled={disabled} onClick={() => onChange(false)}>
          Close {what} tunnel
        </Button>
      </>
    );
  if (!asking)
    return (
      <Button icon={Globe} disabled={disabled} onClick={() => setAsking(true)}>
        Use from a phone
      </Button>
    );
  return (
    <>
      <p className="text-warn">
        Open a temporary public address? {risk} Cloudflare can read its traffic. Stopping the node
        closes the tunnel.
      </p>
      <div className="flex gap-2">
        <Button disabled={busy} onClick={() => setAsking(false)}>
          Cancel
        </Button>
        <Button icon={Globe} busy={busy} disabled={disabled} onClick={() => onChange(true)}>
          Open {what} tunnel
        </Button>
      </div>
    </>
  );
}
