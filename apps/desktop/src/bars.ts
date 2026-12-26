import type { Statistics } from "./bindings/Statistics";

/** How many bars a chart has, and how many of the engine's 5-second steps each one adds up. */
export const ranges = {
  "3 min": { bars: 36, steps: 1 },
  "15 min": { bars: 45, steps: 4 },
  "1 hour": { bars: 60, steps: 12 },
} as const;
export type Range = keyof typeof ranges;

export interface Bar {
  /** Stays the same while the bar moves through the chart. */
  id: number;
  paid: number;
  failed: number;
}

/** The last bar is the current one. Those from before the counting started are empty. */
export function barsOf({ seconds, history }: Statistics, range: Range): Bar[] {
  const { bars, steps } = ranges[range];
  const step = Math.floor(seconds / 5);
  const last = Math.floor(step / steps);
  const result = Array.from({ length: bars }, (_, i) => ({
    id: last - bars + 1 + i,
    paid: 0,
    failed: 0,
  }));
  history.forEach(({ paid, failed }, i) => {
    // Counted from the start, so that a step never moves from one bar to the next.
    const at = Math.floor((step - history.length + 1 + i) / steps);
    const bar = result[at - result[0]!.id];
    if (!bar) return;
    bar.paid += paid;
    bar.failed += failed;
  });
  return result;
}
