import { expect, test } from "vitest";
import type { NetworkEvent } from "./bindings/NetworkEvent";
import type { NetworkEvents } from "./bindings/NetworkEvents";
import { addEvents, filterEvents, noEvents, noFilter } from "./events";

const event = (id: number, at_us: number, more: Partial<NetworkEvent> = {}): NetworkEvent => ({
  id,
  time: "",
  at_us,
  noticed: false,
  kind: "payment_started",
  topic: "payments",
  level: "info",
  node: "alice",
  title: "Payment started",
  detail: "to carol",
  from: null,
  to: "carol",
  amount_msat: 1000,
  fee_msat: null,
  payment_hash: "abc",
  channel: null,
  height: null,
  count: 1,
  took_us: null,
  reason: null,
  ...more,
});

const news = (revision: number, events: NetworkEvent[], more: Partial<NetworkEvents> = {}) => ({
  epoch: 1,
  revision,
  since_us: 0,
  dropped: 0,
  first_id: 1,
  events,
  ...more,
});

const ids = (events: NetworkEvent[]) => events.map((e) => e.id);

test("events are in order of time, not of arrival", () => {
  const first = addEvents(noEvents, news(2, [event(1, 10), event(2, 30)]));
  const all = addEvents(first, news(3, [event(3, 20)]));
  expect(ids(all.events)).toEqual([1, 3, 2]);
});

test("a changed event takes the place of the old one", () => {
  const first = addEvents(noEvents, news(1, [event(1, 10)]));
  const all = addEvents(first, news(2, [event(1, 10, { took_us: 5 })]));
  expect(all.events).toEqual([event(1, 10, { took_us: 5 })]);
});

test("nothing new keeps the same log", () => {
  const log = addEvents(noEvents, news(1, [event(1, 10)]));
  expect(addEvents(log, news(1, []))).toBe(log);
});

test("events go when they are dropped or cleared", () => {
  const log = addEvents(noEvents, news(2, [event(1, 10), event(2, 20)]));
  const next = addEvents(log, news(3, [event(3, 30)], { first_id: 2, dropped: 1 }));
  expect(ids(next.events)).toEqual([2, 3]);
  expect(addEvents(next, news(3, [], { epoch: 2 })).events).toEqual([]);
});

test("filters by every part, but a payment is shown whole", () => {
  const events = [
    event(1, 1),
    event(2, 2, { node: "bob", to: null, detail: "from alice to carol", payment_hash: "def" }),
    event(3, 3, { topic: "blocks", node: "bitcoind", to: null, payment_hash: null }),
    event(4, 4, { node: "dave", to: null, level: "error", reason: "x", detail: "no route" }),
  ];
  const shown = (filter: object) => ids(filterEvents(events, { ...noFilter, ...filter }));
  expect(shown({})).toEqual([1, 2, 3, 4]);
  expect(shown({ topics: ["blocks"] })).toEqual([3]);
  expect(shown({ node: "carol" })).toEqual([1]);
  expect(shown({ problems: true })).toEqual([4]);
  expect(shown({ text: "CAROL bob" })).toEqual([2]);
  expect(shown({ payment: "abc", topics: ["blocks"], text: "x" })).toEqual([1, 4]);
});
