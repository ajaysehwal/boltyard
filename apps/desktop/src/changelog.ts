import { version } from "../package.json";

/** The version of this app. */
export { version };

export type Block =
  | { type: "heading"; text: string }
  | { type: "text"; text: string }
  | { type: "list"; items: string[] };

export interface Release {
  version: string;
  date: string;
  blocks: Block[];
}

/** Every file in `changelog`, which is part of the app, so reading it needs no internet access. */
const files = import.meta.glob<string>("../../../changelog/*.md", {
  query: "?raw",
  import: "default",
  eager: true,
});

/** All releases, the latest first. */
export const releases: Release[] = Object.entries(files)
  .map(([path, text]) => parseRelease(path.split("/").at(-1)!.replace(/\.md$/, ""), text))
  .sort((a, b) => b.version.localeCompare(a.version, "en", { numeric: true }));

/**
 * Reads the part of Markdown that changelogs use: the date on the first line, then `##` headings,
 * `-` lists and paragraphs, each on one line. Pictures are only for the release on GitHub, because the
 * app does not load anything from the internet.
 */
export function parseRelease(version: string, text: string): Release {
  const [date = "", ...lines] = text
    .split("\n")
    .filter((line) => line.trim() && !line.startsWith("!["));
  const blocks: Block[] = [];
  for (const line of lines) {
    const last = blocks.at(-1);
    if (line.startsWith("## ")) blocks.push({ type: "heading", text: line.slice(3) });
    else if (!line.startsWith("- ")) blocks.push({ type: "text", text: line });
    else if (last?.type === "list") last.items.push(line.slice(2));
    else blocks.push({ type: "list", items: [line.slice(2)] });
  }
  return { version, date, blocks };
}

/** Splits a line at its `**bold**` and `` `code` `` parts. */
export const spans = (line: string) =>
  line
    .split(/(\*\*.+?\*\*|`.+?`)/)
    .filter(Boolean)
    .map((part) =>
      part.startsWith("**")
        ? { style: "bold" as const, text: part.slice(2, -2) }
        : part.startsWith("`")
          ? { style: "code" as const, text: part.slice(1, -1) }
          : { style: "plain" as const, text: part },
    );
