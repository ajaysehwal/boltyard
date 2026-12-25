import { ChevronDown, Timer, TimerOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { Position } from "../graph";
import { useAction } from "../store";
import { countdown, interval, units } from "../time";
import { Amount, Button, FormDialog, Select } from "../ui";
import { Menu } from "./Menu";

/** The intervals that are offered, in seconds. */
export const intervals = [30, 60, 300];

const LONGEST = 24 * 60 * 60;

export const useAutoMine = () =>
  useAction(
    (network: string, every: number | null) => api.setAutoMine(network, every).then(() => every),
    (every) => (every ? `Mining a block every ${interval(every)}` : "Automatic mining is off"),
  );

interface Props {
  network: string;
  /** Seconds between blocks, if they are mined automatically. */
  every: number | null;
  /** When the next block comes, in milliseconds since 1970. */
  next: number | null;
  disabled: boolean;
}

/** The second half of the toolbar's Mine button. It also shows that automatic mining is on. */
export function AutoMine({ network, every, next, disabled }: Props) {
  const button = useRef<HTMLButtonElement>(null);
  const [menu, setMenu] = useState<Position>();
  const [custom, setCustom] = useState(false);
  const set = useAutoMine();
  const isCustom = !!every && !intervals.includes(every);
  const label = every ? `Mining a block every ${interval(every)}` : "Mine automatically";
  const open = () => {
    const { left, bottom } = button.current!.getBoundingClientRect();
    setMenu({ x: left, y: bottom + 4 });
  };
  return (
    <>
      <Button
        ref={button}
        icon={every ? Timer : ChevronDown}
        tone={every ? "bitcoin" : undefined}
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={!!menu}
        busy={set.pending}
        disabled={disabled}
        onClick={() => (menu ? setMenu(undefined) : open())}
        className="relative -ml-px overflow-hidden rounded-l-none aria-expanded:bg-hover"
      >
        {every && <Countdown key={next} every={every} at={next} />}
      </Button>
      {menu && (
        <Menu
          label="Mine automatically"
          at={menu}
          groups={[
            [
              ...intervals.map((seconds) => ({
                label: `Every ${interval(seconds)}`,
                icon: Timer,
                checked: seconds === every,
                run: () => set.run([network, seconds]),
              })),
              {
                label: isCustom ? `Every ${interval(every)}…` : "Custom…",
                icon: Timer,
                checked: isCustom,
                run: () => setCustom(true),
              },
            ],
            every
              ? [{ label: "Turn off", icon: TimerOff, run: () => set.run([network, null]) }]
              : [],
          ]}
          onClose={() => setMenu(undefined)}
        />
      )}
      {custom && (
        <IntervalDialog network={network} every={every} onClose={() => setCustom(false)} />
      )}
    </>
  );
}

/** The time until the next block, above a bar that is full when it comes. */
function Countdown({ every, at }: { every: number; at: number | null }) {
  /** All of it while the time is not known yet, which takes a moment after another client's change. */
  const secondsLeft = () =>
    at === null ? every : Math.min(every, Math.max(0, Math.ceil((at - Date.now()) / 1000)));
  const [left, setLeft] = useState(secondsLeft);
  const bar = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (!left || at === null) return;
    // At the next whole second, so that none is skipped or shown twice as long.
    const timer = setTimeout(
      () => setLeft(secondsLeft()),
      Math.max(20, at - Date.now() - (left - 1) * 1000),
    );
    return () => clearTimeout(timer);
  });

  useEffect(() => {
    if (at === null) return;
    const now = Date.now();
    const start = Math.min(1, Math.max(0, 1 - (at - now) / (every * 1000)));
    // Drawn without any work in between, and not affected by a block that comes late.
    const filling = bar.current!.animate(
      [{ transform: `scaleX(${start})` }, { transform: "scaleX(1)" }],
      { duration: Math.max(0, at - now), fill: "forwards" },
    );
    return () => filling.cancel();
  }, [at, every]);

  return (
    <>
      <span
        aria-hidden
        className="text-right tabular-nums"
        style={{ minWidth: `${countdown(every).length - 0.5}ch` }}
      >
        {countdown(left)}
      </span>
      <span
        ref={bar}
        aria-hidden
        className="absolute inset-x-0 bottom-0 h-0.5 origin-left bg-bitcoin"
        style={{ transform: "scaleX(0)" }}
      />
    </>
  );
}

function IntervalDialog({
  network,
  every,
  onClose,
}: {
  network: string;
  every: number | null;
  onClose: () => void;
}) {
  const start = units.find(({ seconds }) => every && every % seconds === 0) ?? units.at(-2)!;
  const [unit, setUnit] = useState(start.seconds);
  const [count, setCount] = useState(every ? every / start.seconds : 10);
  const set = useAutoMine();
  const seconds = count * unit;
  const problem = seconds > LONGEST;
  return (
    <FormDialog
      title="Mine automatically"
      submit="Start mining"
      busy={set.pending}
      disabled={problem}
      onClose={onClose}
      onSubmit={() => set.run([network, seconds], onClose)}
    >
      <div className="grid grid-cols-2 gap-3">
        <Amount label="One block every" unit="" value={count} onChange={setCount} />
        <Select label="Unit" value={unit} onChange={(e) => setUnit(Number(e.target.value))}>
          {units.map(({ name, seconds }) => (
            <option key={name} value={seconds}>
              {name}s
            </option>
          ))}
        </Select>
      </div>
      <p className={problem ? "text-danger" : "text-muted"}>
        {problem
          ? "Choose 24 hours or less."
          : "Saved with the network. It pauses while the network is stopped or the app is closed."}
      </p>
    </FormDialog>
  );
}
