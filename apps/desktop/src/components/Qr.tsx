import { QrCode } from "lucide-react";
import { useMemo, useState } from "react";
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

/** A QR code that stays out of the way until a phone needs it. */
export function QrToggle({ label, value }: { label: string; value: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button icon={QrCode} aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "Hide QR code" : "Show QR code"}
      </Button>
      {open && <Qr label={label} value={value} />}
    </>
  );
}
