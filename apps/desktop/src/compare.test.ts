import { expect, test } from "vitest";
import { compare } from "./compare";

test("differences keep the order of both texts", () => {
  const signs = compare("a\nb\nc\n", "a\nx\nc\nd\n").map((d) => d.sign + d.text);
  expect(signs).toEqual([" a", "-b", "+x", " c", "+d"]);
});
