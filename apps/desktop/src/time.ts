export const clock = (at: Date) =>
  at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** Microseconds since 1970 as a time with milliseconds, as in "14:03:09.250". */
export function exact(micros: number) {
  const at = new Date(micros / 1000);
  const pad = (n: number, digits = 2) => `${n}`.padStart(digits, "0");
  return `${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}.${pad(at.getMilliseconds(), 3)}`;
}

/** How long something took, as in "0.4 ms", "85 ms" or "2.31 s". */
export function duration(micros: number) {
  if (micros < 10_000) return `${(micros / 1000).toFixed(1)} ms`;
  if (micros < 1_000_000) return `${Math.round(micros / 1000)} ms`;
  if (micros < 60_000_000) return `${(micros / 1_000_000).toFixed(2)} s`;
  return countdown(Math.round(micros / 1_000_000));
}

/** Seconds since 1970 as a time if that was today, otherwise as a date. */
export function when(seconds: number) {
  const at = new Date(seconds * 1000);
  if (at.toDateString() === new Date().toDateString()) return `Today, ${clock(at)}`;
  return at.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
}

/** The largest first. */
export const units = [
  { name: "hour", seconds: 3600 },
  { name: "minute", seconds: 60 },
  { name: "second", seconds: 1 },
];

/** The largest unit that needs no fraction, so 90 seconds stay seconds. */
const inUnit = (seconds: number) => {
  const unit = units.find((u) => seconds % u.seconds === 0)!;
  return { unit, count: seconds / unit.seconds };
};

/** As in "every 30 seconds" or "every minute". */
export function interval(seconds: number) {
  const { unit, count } = inUnit(seconds);
  return count === 1 ? unit.name : `${count} ${unit.name}s`;
}

/** Time that is left, as in "0:24" or "1:05:00". */
export function countdown(seconds: number) {
  const [h, m, s] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const pad = (n: number) => `${n}`.padStart(2, "0");
  return h ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}
