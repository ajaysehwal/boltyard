/** Conversions between a node's settings and the text fields they are edited in. */

export const parseLines = (text: string) =>
  text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

export const formatLines = (lines: string[] = []) => lines.join("\n");

export const formatEnv = (env: { [key in string]?: string } = {}) =>
  formatLines(Object.entries(env).map(([name, value]) => `${name}=${value}`));

export function parseEnv(text: string): { env: Record<string, string>; problem?: string } {
  const env: Record<string, string> = {};
  for (const line of parseLines(text)) {
    // Only the first "=" separates; values such as base64 can contain more.
    const [, name, value] = /^([A-Za-z_][A-Za-z0-9_]*)=(.*)$/.exec(line) ?? [];
    if (!name) return { env, problem: `“${line}” is not in the form NAME=value` };
    env[name] = value ?? "";
  }
  return { env };
}
