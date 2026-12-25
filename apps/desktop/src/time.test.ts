import { expect, test } from "vitest";
import { countdown, interval } from "./time";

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
