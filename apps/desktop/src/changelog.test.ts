import { expect, test } from "vitest";
import cargo from "../../../Cargo.toml?raw";
import { parseRelease, releases, spans, version } from "./changelog";

test("the app, its code and the latest changelog have the same version", () => {
  expect(cargo).toContain(`\nversion = "${version}"\n`);
  expect(releases[0]?.version).toBe(version);
});

test("every changelog has a date and says something", () => {
  for (const { version, date, blocks } of releases) {
    expect(date, version).toMatch(/^\d{1,2} [A-Z][a-z]+ \d{4}$/);
    expect(blocks.length, version).toBeGreaterThan(0);
  }
});

test("a changelog is read into headings, lists and text, without pictures", () => {
  expect(
    parseRelease("1.0.0", "1 May 2027\n\nHello.\n\n![A](b.webp)\n\n## New\n\n- One\n- Two\n"),
  ).toEqual({
    version: "1.0.0",
    date: "1 May 2027",
    blocks: [
      { type: "text", text: "Hello." },
      { type: "heading", text: "New" },
      { type: "list", items: ["One", "Two"] },
    ],
  });
});

test("bold and code are told apart from plain text", () => {
  expect(spans("**Fast.** Run `lncli` now")).toEqual([
    { style: "bold", text: "Fast." },
    { style: "plain", text: " Run " },
    { style: "code", text: "lncli" },
    { style: "plain", text: " now" },
  ]);
});
