import type { EventKind } from "./bindings/EventKind";
import type { EventLevel } from "./bindings/EventLevel";
import type { EventTopic } from "./bindings/EventTopic";
import type { NetworkEvent } from "./bindings/NetworkEvent";
import type { NetworkEvents } from "./bindings/NetworkEvents";

/** Made-up events for working on the UI in a plain browser. Never part of a release build. */
export function sampleEvents(hex: (seed: string, length: number) => string) {
  let epoch = 1;
  let first = 1;
  let all: NetworkEvent[] = [];
  let last = 0;

  const add = (
    ago: number,
    node: string,
    kind: EventKind,
    level: EventLevel,
    title: string,
    detail = "",
    more: Partial<NetworkEvent> = {},
  ) => {
    const group = kind.split("_")[0]!;
    const topic = (group === "forward" ? "payments" : `${group}s`) as EventTopic;
    const at_us = Math.round(Date.now() * 1000 - ago * 1000);
    const [, from = null] = /^from (\w+)/.exec(detail) ?? [];
    const [, to = null] = /^(?:from \w+ )?(?:to|with) (\w+)/.exec(detail) ?? [];
    all.push({
      id: ++last,
      time: new Date(at_us / 1000).toISOString().replace("Z", "000Z"),
      at_us,
      noticed: ["nodes", "blocks", "channels"].includes(topic),
      kind,
      topic,
      level,
      node,
      title,
      detail,
      from,
      to,
      amount_msat: null,
      fee_msat: null,
      payment_hash: null,
      channel: null,
      height: null,
      count: 1,
      took_us: null,
      reason: null,
      ...more,
    });
  };

  /** alice pays carol through bob. */
  const pay = (ago: number, sat: number, problem?: "failed" | "held") => {
    const amount_msat = sat * 1000;
    const same = { payment_hash: hex(`payment${last}`, 64), amount_msat };
    const fee = { fee_msat: 1000 + Math.floor(sat / 1000) };
    const channel = "118x1x0";
    add(ago, "carol", "invoice_created", "info", "Invoice created", "", same);
    add(ago - 212, "alice", "payment_started", "info", "Payment started", "to carol", same);
    if (problem === "failed") {
      const reason = "bob did not have enough balance to pass this on";
      const failed = { ...same, reason, channel, count: 3, from: "alice", to: "carol" };
      const tries = `${reason} (3 tries)`;
      add(ago - 266, "bob", "forward_failed", "warning", "Forward failed", tries, failed);
      const end = { ...same, reason, to: "carol", took_us: 148_300 };
      add(ago - 360, "alice", "payment_failed", "error", "Payment failed", reason, end);
      return;
    }
    const way = "from alice to carol";
    add(ago - 271, "bob", "payment_forwarded", "info", "Payment forwarded", way, {
      ...same,
      ...fee,
      channel,
      took_us: problem ? null : 61_200,
    });
    if (problem === "held") {
      add(ago - 318, "carol", "payment_held", "warning", "Payment held", "from alice", same);
      return;
    }
    add(ago - 309, "carol", "payment_received", "success", "Payment received", "from alice", same);
    const settled = { ...same, ...fee, took_us: 173_900 };
    add(ago - 386, "alice", "payment_settled", "success", "Payment settled", "to carol", settled);
  };

  const blocks = (ago: number, count: number, height: number) => {
    const title = count > 1 ? `${count} blocks mined` : "Block mined";
    add(ago, "bitcoind", "block_mined", "info", title, `height ${height}`, { height, count });
  };

  for (const [i, name] of ["bitcoind", "alice", "bob", "carol", "dave"].entries())
    add(312_000 - i * 740, name, "node_started", "info", "Node started");
  blocks(309_500, 1, 113);
  const capacity = { amount_msat: 2_000_000_000 };
  add(241_800, "alice", "channel_opening", "info", "Channel opening", "with bob", capacity);
  blocks(241_100, 6, 119);
  const opened = { ...capacity, channel: "114x1x0" };
  add(239_900, "alice", "channel_opened", "success", "Channel opened", "with bob", opened);
  pay(148_000, 25_000);
  pay(121_300, 1_200);
  blocks(97_400, 1, 120);
  pay(74_200, 900_000, "failed");
  pay(52_600, 48_000, "held");
  const reason = "It was killed, or ran out of memory (exit code 137)";
  add(31_000, "dave", "node_crashed", "error", "Node crashed", reason, { reason });
  add(24_500, "dave", "node_started", "info", "Node started");
  pay(9_300, 3_500);
  if (location.search.includes("live")) setInterval(() => pay(400, 5_000), 3000);

  return {
    after: (seen: [number, number] | null): NetworkEvents => ({
      epoch,
      revision: last,
      since_us: Math.round(Date.now() * 1000),
      dropped: 0,
      first_id: first,
      events: all.filter((e) => seen?.[0] !== epoch || e.id > seen[1]),
    }),
    clear: () => {
      epoch++;
      first = last + 1;
      all = [];
    },
  };
}
