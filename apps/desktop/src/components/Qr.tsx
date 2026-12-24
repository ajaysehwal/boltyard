import { QrCode } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { encode } from "uqr";
import { Button } from "../ui";

/** A QR code. Always dark on white with a quiet margin, because many scanners need both. */
function Qr({ label, value }: { label: string; value: string }) {
  const { size, path } = useMemo(() => {
    const { data, size } = encode(value, { ecc: "L", border: 4 });
    const path = data
      .flatMap((row, y) => row.map((dark, x) => (dark ? `M${x},${y}h1v1h-1z` : "")))
      .join("");
    return { size, path };
  }, [value]);
  return (
    <svg
      role="img"
      aria-label={label}
      viewBox={`0 0 ${size} ${size}`}
      shapeRendering="crispEdges"
      className="mx-auto w-full max-w-72 rounded-lg border border-line bg-white"
    >
      <path d={path} fill="#000" />
    </svg>
  );
}

interface ToggleProps {
  label: string;
  value: string;
  /** A button to share the row with, such as one that copies the same value. */
  children?: ReactNode;
}

/** A QR code that stays out of the way until a phone needs it. */
export function QrToggle({ label, value, children }: ToggleProps) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <div className={`grid gap-2 ${children ? "grid-cols-2" : ""}`}>
        {children}
        <Button icon={QrCode} aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Hide QR" : "Show QR"}
        </Button>
      </div>
      {open && <Qr label={label} value={value} />}
    </>
  );
}
