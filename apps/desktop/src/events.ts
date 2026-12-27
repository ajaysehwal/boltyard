import type { EventTopic } from "./bindings/EventTopic";
import type { NetworkEvent } from "./bindings/NetworkEvent";
import type { NetworkEvents } from "./bindings/NetworkEvents";

export const topics = [
  "payments",
  "invoices",
  "channels",
  "blocks",
  "nodes",
] as const satisfies EventTopic[];

/** Everything that is known about what happened in a network, in order of time. */
export interface EventLog {
  epoch: number;
  revision: number;
  since: number;
  /** How many old events had to make room. */
  dropped: number;
  events: NetworkEvent[];
}

export const noEvents: EventLog = { epoch: 0, revision: 0, since: 0, dropped: 0, events: [] };

/** Returns the same log if nothing happened, so that nothing has to be drawn again. */
export function addEvents(log: EventLog, news: NetworkEvents): EventLog {
  const same = log.epoch === news.epoch;
  if (same && log.revision === news.revision) return log;
  const changed = new Set(news.events.map((e) => e.id));
  const kept = same ? log.events.filter((e) => e.id >= news.first_id && !changed.has(e.id)) : [];
  const events = [...kept, ...news.events].sort((a, b) => a.at_us - b.at_us || a.id - b.id);
  const { epoch, revision, since_us: since, dropped } = news;
  return { epoch, revision, since, dropped, events };
}

export interface EventFilter {
  text: string;
  /** Empty for all of them, as are the others. */
  topics: EventTopic[];
  node: string;
  problems: boolean;
  /** Only what belongs to this payment. Nothing else is filtered then. */
  payment: string | null;
}

export const noFilter: EventFilter = {
  text: "",
  topics: [],
  node: "",
  problems: false,
  payment: null,
};

const wordsOf = (e: NetworkEvent) =>
  [e.node, e.title, e.detail, e.from, e.to, e.payment_hash, e.channel]
    .filter(Boolean)
    .join(" ")
    .toLowerCase();

export function filterEvents(events: NetworkEvent[], filter: EventFilter) {
  if (filter.payment) return events.filter((e) => e.payment_hash === filter.payment);
  const words = filter.text.toLowerCase().split(/\s+/).filter(Boolean);
  return events.filter((e) => {
    if (filter.topics.length && !filter.topics.includes(e.topic)) return false;
    // A payment concerns both of its ends, but only one of them says so.
    if (filter.node && ![e.node, e.from, e.to].includes(filter.node)) return false;
    if (filter.problems && e.level !== "warning" && e.level !== "error") return false;
    if (!words.length) return true;
    const text = wordsOf(e);
    return words.every((w) => text.includes(w));
  });
}
