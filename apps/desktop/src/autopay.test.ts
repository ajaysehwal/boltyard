import { expect, test } from "vitest";
import { problemOf } from "./components/AutoPay";

const nodes = ["alice", "bob"];
const settings = { every: 5, min: 1, max: 10, from: null, to: null };

test("payments need somebody else to pay", () => {
  expect(problemOf(settings, nodes)).toBeUndefined();
  expect(problemOf({ ...settings, from: ["alice"], to: ["bob"] }, nodes)).toBeUndefined();
  expect(problemOf({ ...settings, from: ["alice"], to: ["alice"] }, nodes)).toMatch(/another/);
  expect(problemOf({ ...settings, to: [] }, nodes)).toMatch(/another/);
  expect(problemOf(settings, ["alice"])).toMatch(/another/);
});

test("amounts and times have to make sense", () => {
  expect(problemOf({ ...settings, min: 10 }, nodes)).toBeUndefined();
  expect(problemOf({ ...settings, min: 11 }, nodes)).toMatch(/larger/);
  expect(problemOf({ ...settings, min: 0 }, nodes)).toMatch(/1 sat/);
  expect(problemOf({ ...settings, every: 0 }, nodes)).toMatch(/1 second/);
  expect(problemOf({ ...settings, every: 90_000 }, nodes)).toMatch(/24 hours/);
});
