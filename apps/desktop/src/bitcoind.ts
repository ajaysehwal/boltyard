import type { ImageSettings } from "./bindings/ImageSettings";
import type { NodeKind } from "./bindings/NodeKind";
import type { NodeSpec } from "./bindings/NodeSpec";

const major = (version: string) => Number(version.split(/[.-]/)[0]);

/**
 * The version that the Bitcoin Core node of a network has to move to before it can have nodes of
 * these kinds, or undefined if it can stay.
 */
export function neededBitcoind(
  kinds: NodeKind[],
  nodes: NodeSpec[],
  images: ImageSettings[] = [],
): string | undefined {
  const chain = nodes.find((n) => n.kind === "bitcoind");
  const needed = images.find((i) => i.bitcoind && kinds.includes(i.kind))?.bitcoind;
  // Nobody knows what other images contain.
  if (!chain || !needed || chain.image) return undefined;
  const current =
    chain.version ?? images.find((i) => i.kind === "bitcoind")?.default_version ?? needed;
  // Tags such as `latest` have no number, and are never older.
  return major(current) < major(needed) ? needed : undefined;
}
