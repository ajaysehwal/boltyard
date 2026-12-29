import { expect, test } from "vitest";
import { countdown, duration, exact, interval } from "./time";

test("intervals use the largest unit that fits", () => {
  expect([1, 30, 60, 90, 300, 3600, 5400].map(interval)).toEqual([
    "second",
    "30 seconds",
    "minute",
    "90 seconds",
    "5 minutes",
    "hour",
    "90 minutes",
  ]);
});

test("time that is left reads like a clock", () => {
  expect([0, 24, 60, 272, 3900].map(countdown)).toEqual([
    "0:00",
    "0:24",
    "1:00",
    "4:32",
    "1:05:00",
  ]);
});

test("short times keep their milliseconds", () => {
  const at = new Date(2026, 0, 31, 9, 5, 7, 42).getTime() * 1000 + 999;
  expect(exact(at)).toBe("09:05:07.042");
  expect([0, 412, 85_400, 2_314_000, 65_000_000].map(duration)).toEqual([
    "0.0 ms",
    "0.4 ms",
    "85 ms",
    "2.31 s",
    "1:05",
  ]);
});
