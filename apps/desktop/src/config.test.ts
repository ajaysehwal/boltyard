import { expect, test } from "vitest";
import { formatEnv, parseEnv, parseLines } from "./config";

test("arguments are split by line, not by space", () => {
  expect(parseLines(" --alias=my node \n\n--debug\n")).toEqual(["--alias=my node", "--debug"]);
});

test("environment variables survive a round trip", () => {
  const env = { TOKEN: "YWJj==", EMPTY: "" };
  expect(parseEnv(formatEnv(env))).toEqual({ env });
});

test("a malformed variable is reported", () => {
  expect(parseEnv("OK=1\nnot valid").problem).toContain("not valid");
  expect(parseEnv("1X=1").problem).toBeDefined();
});
