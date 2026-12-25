export const clock = (at: Date) =>
  at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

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
