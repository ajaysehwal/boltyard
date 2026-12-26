import { RotateCcw } from "lucide-react";
import { useState } from "react";
import { api } from "../api";
import type { Statistics as Numbers } from "../bindings/Statistics";
import { type Bar, type Range, barsOf, ranges } from "../bars";
import { useAction, useStatistics } from "../store";
import { interval } from "../time";
import { IconButton, KindMark, Segmented, sats } from "../ui";

const names = Object.keys(ranges) as Range[];

/** What happens in the network, from the moment this is first opened. */
export function Statistics({ network, active }: { network: string; active: boolean }) {
  const { data, error } = useStatistics(network, active);
  const [range, setRange] = useState<Range>("3 min");
  const reset = useAction(api.resetStatistics);
  if (error) return <p className="p-4 break-words text-warn select-text">{String(error)}</p>;
  if (!data) return <p className="p-4 text-muted">Reading the first numbers…</p>;
  return (
    <div className="@container h-full overflow-y-auto">
      <div className="flex flex-wrap items-center gap-x-7 gap-y-2 px-4 pt-3 tabular-nums">
        <Total label="Paid" value={sats(data.paid)} />
        <Total label="Failed" value={sats(data.failed)} tone={data.failed ? "text-danger" : ""} />
        <Total label="Amount sent" value={`${sats(data.amount_msat / 1000)} sat`} />
        <Total label="Routing fees" value={`${sats(data.fee_msat)} msat`} />
        <span className="flex-1" />
        <div className="flex items-center gap-2">
          <Segmented label="Time shown" options={names} value={range} onChange={setRange} />
          <IconButton
            icon={RotateCcw}
            label="Start over from zero"
            busy={reset.pending}
            onClick={() => reset.run([network])}
          />
        </div>
      </div>
      {data.missed && (
        <p role="status" className="px-4 pt-2 text-warn">
          There were more payments at once than nodes report, so the real numbers are higher.
        </p>
      )}
      <div className="grid gap-x-8 gap-y-4 p-4 @3xl:grid-cols-2">
        <Chart bars={barsOf(data, range)} range={range} />
        <Nodes nodes={data.nodes} />
      </div>
    </div>
  );
}

function Total({ label, value, tone = "" }: { label: string; value: string; tone?: string }) {
  return (
    <div>
      <div className="text-muted">{label}</div>
      <div className={`text-[16px] font-semibold ${tone}`}>{value}</div>
    </div>
  );
}

function Chart({ bars, range }: { bars: Bar[]; range: Range }) {
  const highest = Math.max(4, ...bars.map((b) => b.paid + b.failed));
  const sum = (of: "paid" | "failed") => bars.reduce((all, b) => all + b[of], 0);
  const every = interval(ranges[range].steps * 5);
  return (
    <figure className="flex min-w-0 flex-col gap-2">
      <figcaption className="flex justify-between text-muted">
        Payments every {every}
        <span className="flex gap-3">
          <Key color="bg-ok">Paid</Key>
          <Key color="bg-danger">Failed</Key>
        </span>
      </figcaption>
      <div className="flex gap-2">
        <div
          role="img"
          aria-label={`${sum("paid")} paid and ${sum("failed")} failed payments in the last ${range}`}
          className="flex h-28 min-w-0 flex-1 items-end gap-0.5 border-b border-line-strong"
        >
          {bars.map(({ id, paid, failed }) => (
            <div
              key={id}
              title={paid + failed ? `${paid} paid, ${failed} failed` : undefined}
              className="flex h-full min-w-0 flex-1 flex-col justify-end"
            >
              <div className="bg-danger" style={{ height: `${(failed / highest) * 100}%` }} />
              <div className="bg-ok" style={{ height: `${(paid / highest) * 100}%` }} />
            </div>
          ))}
        </div>
        <div
          aria-hidden
          className="flex min-w-4 flex-col justify-between text-[11px] leading-none text-muted tabular-nums"
        >
          <span>{sats(highest)}</span>
          <span>0</span>
        </div>
      </div>
      <div aria-hidden className="flex justify-between pr-6 text-[11px] text-muted">
        <span>{range} ago</span>
        <span>Now</span>
      </div>
    </figure>
  );
}

function Key({ color, children }: { color: string; children: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <span aria-hidden className={`size-2 rounded-xs ${color}`} />
      {children}
    </span>
  );
}

const columns = ["Sent", "Failed", "Received", "Routed", "Earned", "CPU", "Memory"];

function Nodes({ nodes }: { nodes: Numbers["nodes"] }) {
  return (
    <div className="min-w-0 overflow-x-auto">
      <table className="w-full text-right whitespace-nowrap tabular-nums">
        <thead className="text-muted">
          <tr>
            <th className="pb-2 text-left font-normal">Node</th>
            {columns.map((name) => (
              <th key={name} className="pb-2 pl-3 font-normal">
                {name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {nodes.map((n) => {
            const lightning = n.kind !== "bitcoind";
            const counts = [n.sent, n.failed, n.received, n.routed].map(sats);
            const cells = [
              ...(lightning ? [...counts, `${sats(n.earned_msat)} msat`] : Array(5).fill("")),
              n.cpu_percent === null ? "–" : `${n.cpu_percent.toFixed(1)}%`,
              n.memory_bytes === null ? "–" : `${sats(n.memory_bytes / 1_000_000)} MB`,
            ];
            return (
              <tr key={n.name} className="border-t border-line">
                <th className="py-1.5 text-left font-medium">
                  <span className="flex items-center gap-2">
                    <span className="max-w-36 truncate">{n.name}</span>
                    <KindMark kind={n.kind} />
                  </span>
                </th>
                {cells.map((cell, i) => (
                  <td key={columns[i]} className="py-1.5 pl-3">
                    {cell}
                  </td>
                ))}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
