import {
  ArrowLeft,
  CircleAlert,
  CircleCheck,
  Download,
  Dot,
  Eraser,
  type LucideIcon,
  Pause,
  Play,
  Route,
  Search,
  TriangleAlert,
  X,
} from "lucide-react";
import { type KeyboardEvent, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import type { EventLevel } from "../bindings/EventLevel";
import type { NetworkEvent } from "../bindings/NetworkEvent";
import type { NodeState } from "../bindings/NodeState";
import { type EventFilter, filterEvents, noEvents, noFilter, topics } from "../events";
import { useAction, useEvents, useToast } from "../store";
import { duration, exact } from "../time";
import { Button, CopyRow, IconButton, Row, sats } from "../ui";

const ROW_HEIGHT = 28;
/** Rows outside of the view that are drawn anyway, so that scrolling never shows a gap. */
const SPARE_ROWS = 10;
const list = "event-list";

const levels: Record<EventLevel, { icon: LucideIcon; color: string }> = {
  info: { icon: Dot, color: "text-muted" },
  success: { icon: CircleCheck, color: "text-ok" },
  warning: { icon: TriangleAlert, color: "text-warn" },
  error: { icon: CircleAlert, color: "text-danger" },
};

interface Props {
  network: string;
  nodes: NodeState[];
  active: boolean;
}

/** What happened on all nodes of the network, in one list. */
export function Events({ network, nodes, active }: Props) {
  const { data = noEvents, error } = useEvents(network, active);
  const [filter, setFilter] = useState<EventFilter>(noFilter);
  const change = (part: Partial<EventFilter>) => setFilter((all) => ({ ...all, ...part }));
  /** The list as it was when it was paused. */
  const [paused, setPaused] = useState<typeof data | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const clear = useAction(api.clearEvents);
  const toast = useToast();
  const save = useAction(api.exportEvents);
  const saved = (count: number | null) => {
    if (count !== null) toast(`${sats(count)} ${count === 1 ? "event" : "events"} saved`);
  };

  // A list from before it was cleared, or of dropped events, is nothing to come back to.
  const log = paused?.epoch === data.epoch ? paused : data;
  const shown = useMemo(() => filterEvents(log.events, filter), [log, filter]);
  const event = log.events.find((e) => e.id === selected);
  const waiting = paused && log === paused ? countAfter(data.events, paused.events) : 0;
  const isFiltered = JSON.stringify(filter) !== JSON.stringify(noFilter);

  const follow = (payment: string | null) => change({ payment });
  if (error) return <p className="p-4 break-words text-warn select-text">{String(error)}</p>;
  return (
    <div className="@container flex h-full flex-col">
      <div className="flex min-h-10 shrink-0 items-center gap-1.5 border-b border-line pr-2 pl-3">
        {filter.payment ? (
          <>
            <Button variant="ghost" icon={ArrowLeft} onClick={() => follow(null)}>
              All events
            </Button>
            <span className="min-w-0 flex-1 truncate">
              Payment <span className="font-mono text-[12px] text-muted">{filter.payment}</span>
            </span>
          </>
        ) : (
          <Filters filter={filter} nodes={nodes} onChange={change} />
        )}
        <IconButton
          icon={paused ? Play : Pause}
          label={paused ? "Continue" : "Pause"}
          aria-pressed={!!paused}
          className="aria-pressed:bg-hover aria-pressed:text-text"
          onClick={() => setPaused(paused ? null : data)}
        />
        <IconButton
          icon={Eraser}
          label="Clear"
          disabled={!data.events.length}
          onClick={() => {
            setPaused(null);
            clear.run([network]);
          }}
        />
        <Button
          icon={Download}
          busy={save.pending}
          disabled={!shown.length}
          title="Saves the events that are shown as JSON, without keys, invoices or passwords"
          onClick={() => save.run([network, shown.map((e) => e.id)], saved)}
        >
          Export
        </Button>
      </div>
      <div className="flex min-h-0 flex-1">
        <div className="flex min-w-0 flex-1 flex-col">
          {shown.length ? (
            <List
              events={shown}
              follows={!paused}
              isPayment={!!filter.payment}
              selected={selected}
              onSelect={setSelected}
            />
          ) : (
            <p className="m-auto max-w-sm px-4 text-center text-muted">
              {isFiltered && log.events.length
                ? "No event matches the filter."
                : "Nothing has happened yet. Payments, channels, blocks and nodes that start or stop show up here."}
            </p>
          )}
          <p
            role="status"
            className="flex h-6 shrink-0 items-center gap-3 border-t border-line px-3 text-[11px] text-muted tabular-nums"
          >
            <span>
              {isFiltered
                ? `${sats(shown.length)} of ${sats(log.events.length)} events`
                : `${sats(log.events.length)} ${log.events.length === 1 ? "event" : "events"}`}
            </span>
            {data.dropped > 0 && <span>{sats(data.dropped)} older ones made room</span>}
            {paused && <span className="text-warn">Paused, {sats(waiting)} new</span>}
          </p>
        </div>
        {event && (
          <Details
            event={event}
            isFollowed={!!event.payment_hash && filter.payment === event.payment_hash}
            onFollow={() => follow(event.payment_hash)}
            onClose={() => setSelected(null)}
          />
        )}
      </div>
    </div>
  );
}

function countAfter(events: NetworkEvent[], before: NetworkEvent[]) {
  const known = new Set(before.map((e) => e.id));
  return events.filter((e) => !known.has(e.id)).length;
}

interface FilterProps {
  filter: EventFilter;
  nodes: NodeState[];
  onChange: (part: Partial<EventFilter>) => void;
}

const chip =
  "h-6.5 shrink-0 rounded-md px-2.5 font-medium text-muted hover:text-text aria-pressed:bg-hover aria-pressed:text-text";

function Filters({ filter, nodes, onChange }: FilterProps) {
  return (
    <>
      <Search size={14} aria-hidden className="shrink-0 text-muted" />
      <input
        aria-label="Search events"
        placeholder="Search"
        autoComplete="off"
        spellCheck={false}
        value={filter.text}
        onChange={(e) => onChange({ text: e.target.value })}
        className="h-8 min-w-16 flex-1 bg-transparent select-text placeholder:text-muted/70 focus:outline-none"
      />
      <div role="group" aria-label="Types of events" className="flex min-w-0 overflow-x-auto">
        {topics.map((topic) => {
          const on = filter.topics.includes(topic);
          const others = filter.topics.filter((t) => t !== topic);
          return (
            <button
              key={topic}
              type="button"
              aria-pressed={on}
              onClick={() => onChange({ topics: on ? others : [...others, topic] })}
              className={`${chip} first-letter:uppercase`}
            >
              {topic}
            </button>
          );
        })}
        <span aria-hidden className="mx-1.5 my-1 w-px shrink-0 bg-line" />
        <button
          type="button"
          aria-pressed={filter.problems}
          title="Only failures and warnings"
          onClick={() => onChange({ problems: !filter.problems })}
          className={chip}
        >
          Problems
        </button>
      </div>
      <select
        aria-label="Node"
        value={filter.node}
        onChange={(e) => onChange({ node: e.target.value })}
        className="h-8 max-w-32 shrink-0 rounded-md bg-transparent px-1 text-muted hover:text-text"
      >
        <option value="">All nodes</option>
        {nodes.map((n) => (
          <option key={n.name}>{n.name}</option>
        ))}
      </select>
    </>
  );
}

interface ListProps {
  events: NetworkEvent[];
  /** Whether it stays at the end while that is in view. */
  follows: boolean;
  /** Shows the time since the first event instead of the time of day. */
  isPayment: boolean;
  selected: number | null;
  onSelect: (id: number | null) => void;
}

/** Only draws the rows that are in view, because there can be thousands. */
function List({ events, follows, isPayment, selected, onSelect }: ListProps) {
  const view = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  const [{ top, height }, setView] = useState({ top: 0, height: 0 });

  useEffect(() => {
    const el = view.current!;
    const observer = new ResizeObserver(() => {
      if (pinned.current) el.scrollTop = el.scrollHeight;
      setView({ top: el.scrollTop, height: el.clientHeight });
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useLayoutEffect(() => {
    if (follows && pinned.current) view.current!.scrollTop = view.current!.scrollHeight;
  }, [events, follows]);

  const move = (e: KeyboardEvent) => {
    if (e.key === "Escape") return onSelect(null);
    const now = events.findIndex((event) => event.id === selected);
    const last = events.length - 1;
    const target = {
      ArrowDown: now < 0 ? 0 : Math.min(now + 1, last),
      ArrowUp: now < 0 ? last : Math.max(now - 1, 0),
      Home: 0,
      End: last,
    }[e.key];
    if (target === undefined) return;
    e.preventDefault();
    onSelect(events[target]!.id);
    pinned.current = target === last;
    const el = view.current!;
    const y = target * ROW_HEIGHT;
    if (y < el.scrollTop) el.scrollTop = y;
    else if (y + ROW_HEIGHT > el.scrollTop + el.clientHeight)
      el.scrollTop = y + ROW_HEIGHT - el.clientHeight;
  };

  const from = Math.max(0, Math.floor(top / ROW_HEIGHT) - SPARE_ROWS);
  const to = Math.ceil((top + height) / ROW_HEIGHT) + SPARE_ROWS;
  const start = events[0]!.at_us;
  return (
    <div
      ref={view}
      role="listbox"
      aria-label="Events"
      aria-activedescendant={selected === null ? undefined : `${list}-${selected}`}
      tabIndex={0}
      onKeyDown={move}
      onScroll={({ currentTarget: el }) => {
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < ROW_HEIGHT;
        setView({ top: el.scrollTop, height: el.clientHeight });
      }}
      className="min-h-0 flex-1 overflow-y-auto focus-visible:outline-none"
    >
      <div className="relative" style={{ height: events.length * ROW_HEIGHT }}>
        {events.slice(from, to).map((event, i) => {
          const { icon: Icon, color } = levels[event.level];
          const { fee_msat, amount_msat } = event;
          return (
            <div
              key={event.id}
              id={`${list}-${event.id}`}
              role="option"
              aria-selected={event.id === selected}
              aria-posinset={from + i + 1}
              aria-setsize={events.length}
              onClick={() => onSelect(event.id === selected ? null : event.id)}
              style={{ top: (from + i) * ROW_HEIGHT, height: ROW_HEIGHT }}
              className="absolute inset-x-0 flex items-center gap-3 px-3 whitespace-nowrap hover:bg-hover/60 aria-selected:bg-accent/12"
            >
              <span className="w-22 shrink-0 font-mono text-[12px] text-muted">
                {isPayment ? `+${duration(event.at_us - start)}` : exact(event.at_us)}
              </span>
              <Icon
                size={14}
                strokeWidth={event.level === "info" ? 4 : 2}
                aria-label={event.level}
                className={`shrink-0 ${color}`}
              />
              <span className="w-24 shrink-0 truncate font-medium">{event.node}</span>
              <span className="w-36 shrink-0 truncate">{event.title}</span>
              <span className="min-w-0 flex-1 truncate text-muted">{event.detail}</span>
              <span className="hidden shrink-0 text-muted tabular-nums @2xl:block">
                {fee_msat !== null && `fee ${sats(fee_msat)} msat`}
              </span>
              <span className="w-28 shrink-0 text-right tabular-nums">
                {amount_msat !== null && `${sats(amount_msat / 1000)} sat`}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

interface DetailsProps {
  event: NetworkEvent;
  isFollowed: boolean;
  onFollow: () => void;
  onClose: () => void;
}

function Details({ event, isFollowed, onFollow, onClose }: DetailsProps) {
  const { amount_msat, fee_msat, took_us } = event;
  return (
    <aside
      aria-label="Event details"
      className="flex w-80 shrink-0 flex-col gap-2 overflow-y-auto border-l border-line bg-surface p-3 @max-2xl:w-64"
    >
      <div className="flex items-center justify-between">
        <h3 className="font-semibold">{event.title}</h3>
        <IconButton icon={X} label="Close details" className="size-6!" onClick={onClose} />
      </div>
      {event.reason && (
        <p className={`break-words select-text ${levels[event.level].color}`}>{event.reason}</p>
      )}
      {event.payment_hash && !isFollowed && (
        <Button icon={Route} onClick={onFollow}>
          Follow this payment
        </Button>
      )}
      <div>
        <Row label={event.noticed ? "Noticed at" : "Time"}>{exact(event.at_us)}</Row>
        <Row label="Node">{event.node}</Row>
        {event.from && <Row label="From">{event.from}</Row>}
        {event.to && <Row label={event.topic === "channels" ? "With" : "To"}>{event.to}</Row>}
        {amount_msat !== null && (
          <Row label={event.topic === "channels" ? "Capacity" : "Amount"}>
            {sats(amount_msat / 1000)} sat
          </Row>
        )}
        {fee_msat !== null && <Row label="Fee">{sats(fee_msat)} msat</Row>}
        {took_us !== null && <Row label="Took">{duration(took_us)}</Row>}
        {event.height !== null && <Row label="Height">{sats(event.height)}</Row>}
        {event.count > 1 && event.topic === "payments" && <Row label="Tries">{event.count}</Row>}
        {event.channel && <Row label="Channel">{event.channel}</Row>}
      </div>
      {event.payment_hash && <CopyRow label="Payment hash" value={event.payment_hash} />}
      {event.noticed && (
        <p className="text-muted">
          No node says exactly when this happened, so the time is when Boltyard noticed it.
        </p>
      )}
    </aside>
  );
}
