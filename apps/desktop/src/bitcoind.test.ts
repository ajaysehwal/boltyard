import { expect, test } from "vitest";
import type { ImageSettings } from "./bindings/ImageSettings";
import type { NodeKind } from "./bindings/NodeKind";
import type { NodeSpec } from "./bindings/NodeSpec";
import { neededBitcoind } from "./bitcoind";

const image = (kind: NodeKind, bitcoind: string | null = null): ImageSettings => ({
  kind,
  repository: kind,
  version: "31.3",
  default_version: "31.3",
  bitcoind,
});
const images = [image("bitcoind"), image("lnd"), image("eclair", "32.1")];
const chain = (rest: Partial<NodeSpec>) =>
  [{ name: "bitcoind", kind: "bitcoind", ...rest }] as NodeSpec[];

test("only Eclair moves an older Bitcoin Core", () => {
  expect(neededBitcoind(["lnd"], chain({ version: "31.3" }), images)).toBeUndefined();
  expect(neededBitcoind(["lnd", "eclair"], chain({ version: "31.3" }), images)).toBe("32.1");
  expect(neededBitcoind(["eclair"], chain({}), images)).toBe("32.1");
  expect(neededBitcoind(["eclair"], chain({ version: "9.0" }), images)).toBe("32.1");
});

test("one that is new enough, or that nobody can tell, stays", () => {
  for (const version of ["32.0", "32.1-alpine", "33", "latest"])
    expect(neededBitcoind(["eclair"], chain({ version }), images)).toBeUndefined();
  expect(
    neededBitcoind(["eclair"], chain({ version: "30.0", image: "mine" }), images),
  ).toBeUndefined();
});
