import { expect, test } from "vitest";
import { barsOf } from "./bars";
import type { Statistics } from "./bindings/Statistics";

const statistics = (seconds: number, paid: number[]): Statistics => ({
  seconds,
  paid: 0,
  failed: 0,
  amount_msat: 0,
  fee_msat: 0,
  missed: false,
  nodes: [],
  history: paid.map((paid) => ({ paid, failed: 1 })),
});

test("the last bar is the current step", () => {
  const bars = barsOf(statistics(12, [1, 2, 3]), "3 min");
  expect(bars).toHaveLength(36);
  expect(bars.slice(-4).map((b) => b.paid)).toEqual([0, 1, 2, 3]);
  expect(bars.at(-1)).toEqual({ id: 2, paid: 3, failed: 1 });
});

test("a step stays in its bar as time goes on", () => {
  const bar = (seconds: number, paid: number[], id: number) =>
    barsOf(statistics(seconds, paid), "15 min").find((b) => b.id === id)?.paid;
  expect(bar(15, [1, 1, 1, 1], 0)).toBe(4);
  expect(bar(20, [1, 1, 1, 1, 5], 0)).toBe(4);
  expect(bar(20, [1, 1, 1, 1, 5], 1)).toBe(5);
});

test("an hour that has begun to roll keeps its bars", () => {
  const full = Array<number>(720).fill(1);
  const bars = barsOf(statistics(3600 + 30, full), "1 hour");
  expect(bars.map((b) => b.paid)).toEqual([...Array(59).fill(12), 7]);
});
