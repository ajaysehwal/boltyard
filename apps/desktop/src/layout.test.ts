import { expect, test } from "vitest";
import { checkLayout } from "./layout";

const layout = (nodes: unknown, ends: unknown = {}) =>
  JSON.stringify([JSON.stringify(nodes), JSON.stringify(ends)]);

test("a layout stays as it is", () => {
  const good = layout({ alice: { x: 1, y: -2.5 } }, { "ab:0": { from: "left", to: "right" } });
  expect(checkLayout(good)).toBe(good);
  expect(checkLayout("[null,null]")).toBe(layout({}));
});

test("what the canvas cannot draw is dropped", () => {
  const nodes = {
    a: { x: 1, y: 2 },
    b: { x: "z", y: 1 },
    c: null,
    d: { x: "1", y: 1 },
    e: { x: 1e99, y: 0 },
  };
  expect(checkLayout(layout(nodes, { x: { from: "top", to: "left" } }))).toBe(
    layout({ a: { x: 1, y: 2 } }),
  );
  for (const bad of ["", "7", "{}", '["{"]', "[[]]"]) expect(checkLayout(bad)).toBeUndefined();
});
