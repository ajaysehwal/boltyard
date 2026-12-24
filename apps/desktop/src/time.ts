export const clock = (at: Date) =>
  at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** Seconds since 1970 as a time if that was today, otherwise as a date. */
export function when(seconds: number) {
  const at = new Date(seconds * 1000);
  if (at.toDateString() === new Date().toDateString()) return `Today, ${clock(at)}`;
  return at.toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
}
