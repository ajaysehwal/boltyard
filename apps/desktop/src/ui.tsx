import {
  ChevronDown,
  ChevronRight,
  Copy,
  LoaderCircle,
  type LucideIcon,
  PanelLeft,
  X,
} from "lucide-react";
import {
  type ComponentProps,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  type SelectHTMLAttributes,
  useEffect,
  useId,
  useRef,
} from "react";
import type { NodeKind } from "./bindings/NodeKind";
import bitcoind from "./logos/bitcoind.svg";
import cashu from "./logos/cashu.svg";
import cln from "./logos/cln.png";
import eclair from "./logos/eclair.png";
import litd from "./logos/litd.svg";
import lnd from "./logos/lnd.png";
import type { NodeStatus } from "./bindings/NodeStatus";
import { usePreferences } from "./preferences";
import { useCopy } from "./store";

const number = new Intl.NumberFormat("en-US");
export const sats = (value: number) => number.format(Math.floor(value));

const compact = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 2 });
/** For places where an exact amount would only be in the way, such as 1.25M. */
export const short = (value: number) => compact.format(value);

export const kinds: Record<NodeKind, { label: string; color: string; logo?: string }> = {
  bitcoind: { label: "Bitcoin Core", color: "text-bitcoin", logo: bitcoind },
  lnd: { label: "LND", color: "text-lnd", logo: lnd },
  cln: { label: "Core Lightning", color: "text-cln", logo: cln },
  litd: { label: "Lightning Terminal", color: "text-litd", logo: litd },
  eclair: { label: "Eclair", color: "text-eclair", logo: eclair },
  "ldk-server": { label: "LDK Server", color: "text-ldk" },
};

/** What the app offers for new nodes. LDK Server is on hold here; the engine still supports it. */
export const offered = ["lnd", "cln", "eclair", "litd"] as const satisfies NodeKind[];

/** The logo of an implementation. `beside` is for places that also have its name. */
export function KindMark({ kind, beside }: { kind: NodeKind; beside?: boolean }) {
  const { label, logo } = kinds[kind];
  if (logo)
    return (
      <img
        src={logo}
        alt={beside ? "" : label}
        title={beside ? undefined : label}
        draggable={false}
        className="size-5.5 shrink-0 object-contain"
      />
    );
  return (
    <span
      aria-hidden={beside}
      className="shrink-0 rounded bg-ldk/12 px-1.5 py-0.5 text-[10px] leading-none font-semibold tracking-wide text-ldk"
    >
      LDK
    </span>
  );
}

/** The logo of Cashu, next to text that says what it stands for. */
export const CashuLogo = ({ className = "size-4" }: { className?: string }) => (
  <img src={cashu} alt="" draggable={false} className={`shrink-0 object-contain ${className}`} />
);

const variants = {
  primary: "bg-accent text-on-accent hover:brightness-110 disabled:bg-hover disabled:text-muted",
  secondary: "border border-line-strong bg-raised hover:bg-hover",
  /** Turns something off that can be turned on again, so it is quieter than `danger`. */
  off: "border border-line-strong bg-raised text-danger hover:bg-hover",
  ghost: "text-muted hover:bg-hover hover:text-text",
  danger: "border border-danger/40 bg-danger/8 text-danger hover:bg-danger/16",
};

/** Colours an icon by what the button does. Only for actions with a well-known colour. */
export const tones = {
  ok: "fill-current text-ok",
  danger: "fill-current text-danger",
  bitcoin: "text-bitcoin",
  accent: "text-accent",
};

interface ButtonProps extends ComponentProps<"button"> {
  variant?: keyof typeof variants;
  icon?: LucideIcon;
  tone?: keyof typeof tones;
  /** Shows a spinner in place of the icon and blocks further clicks. */
  busy?: boolean;
}

/** Every button in the app. One height, so any two can sit next to each other. */
export function Button({
  variant = "secondary",
  icon,
  tone,
  busy,
  disabled,
  children,
  className = "",
  ...props
}: ButtonProps) {
  const Icon = busy ? LoaderCircle : icon;
  return (
    <button
      type="button"
      disabled={disabled || busy}
      className={`inline-flex h-8 shrink-0 items-center justify-center gap-2 rounded-md font-medium whitespace-nowrap transition-colors disabled:pointer-events-none ${variant === "primary" ? "" : "disabled:opacity-45"} ${children ? "px-3" : "w-8"} ${variants[variant]} ${className}`}
      {...props}
    >
      {Icon && (
        <Icon
          size={15}
          strokeWidth={2}
          aria-hidden
          className={busy ? "animate-spin" : tone && tones[tone]}
        />
      )}
      {children}
    </button>
  );
}

/** The text of a button that shrinks to its icon where the window has no room for it. Needs a title. */
export const Shrinking = ({ when, children }: { when: boolean; children: ReactNode }) => (
  <span className={when ? "max-[1150px]:sr-only" : ""}>{children}</span>
);

/** A button that is only an icon. The label is its tooltip and its accessible name. */
export function IconButton({
  label,
  className = "",
  ...props
}: ButtonProps & { label: string; icon: LucideIcon }) {
  return (
    <Button variant="ghost" aria-label={label} title={label} className={className} {...props} />
  );
}

/**
 * The second click for what cannot be undone. Takes the place of the first button, and has the focus
 * until it is clicked or dismissed.
 */
export function ConfirmButton({ onDismiss, ...props }: ButtonProps & { onDismiss: () => void }) {
  return (
    <Button
      autoFocus
      variant="danger"
      onBlur={onDismiss}
      // Safari's engine takes the focus from a button that is pressed, so it would be gone before
      // the click.
      onMouseDown={(e) => e.preventDefault()}
      {...props}
    />
  );
}

export const control =
  "h-8 w-full rounded-md border border-line-strong bg-canvas px-3 select-text placeholder:text-muted/70 focus:border-accent focus:outline-none";

interface FieldProps extends ComponentProps<"input"> {
  label: string;
}

/** Pass to a ref to make the surrounding form refuse to submit and explain why. */
export const invalid =
  (problem: string | undefined) => (el: HTMLInputElement | HTMLTextAreaElement | null) =>
    el?.setCustomValidity(problem ?? "");

export function Field({ label, className = "", ...props }: FieldProps) {
  const id = useId();
  return (
    <div className={`flex min-w-0 flex-col gap-1.5 ${className}`}>
      <label htmlFor={id} className="text-muted">
        {label}
      </label>
      <input id={id} autoComplete="off" spellCheck={false} className={control} {...props} />
    </div>
  );
}

/** Names of networks, nodes and snapshots all follow the same rules. */
export const NAME = {
  required: true,
  maxLength: 32,
  pattern: "[a-z0-9]+(-[a-z0-9]+)*",
  title: "Lowercase letters, digits and single hyphens",
};

export function firstFree(prefix: string, taken: string[]) {
  let n = 1;
  while (taken.includes(`${prefix}-${n}`)) n++;
  return `${prefix}-${n}`;
}

export function NameField({
  label = "Name",
  problem,
  ...props
}: Partial<FieldProps> & { problem?: string }) {
  return <Field label={label} ref={invalid(problem)} {...NAME} {...props} />;
}

interface AmountProps {
  label: string;
  value: number;
  onChange: (value: number) => void;
  min?: number;
  unit?: string;
}

/** A whole number, shown with thousands separators so large amounts can be read. */
export function Amount({ label, value, onChange, min = 1, unit = "sat" }: AmountProps) {
  const id = useId();
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <label htmlFor={id} className="text-muted">
        {label}
      </label>
      <div className="relative">
        <input
          ref={invalid(value < min ? `Enter at least ${sats(min)}` : undefined)}
          id={id}
          inputMode="numeric"
          autoComplete="off"
          className={`${control} pr-14 tabular-nums`}
          value={value ? sats(value) : ""}
          onChange={(e) => onChange(Number(e.target.value.replace(/\D/g, "").slice(0, 15)))}
        />
        <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center text-muted">
          {unit}
        </span>
      </div>
    </div>
  );
}

interface TextAreaProps {
  label: string;
  hint: string;
  value: string;
  placeholder?: string;
  problem?: string;
  onChange: (value: string) => void;
}

/** A list with one entry per line. */
export function TextArea({ label, hint, value, placeholder, problem, onChange }: TextAreaProps) {
  const id = useId();
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="text-muted">
        {label}
      </label>
      <textarea
        ref={invalid(problem)}
        id={id}
        aria-describedby={`${id}-hint`}
        rows={Math.max(3, value.split("\n").length)}
        spellCheck={false}
        autoCapitalize="off"
        placeholder={placeholder}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className={`${control} h-auto resize-none py-2 font-mono text-[12px] leading-relaxed`}
      />
      <p id={`${id}-hint`} className={problem ? "text-danger" : "text-muted"}>
        {problem ?? hint}
      </p>
    </div>
  );
}

export function Select({
  label,
  children,
  ...props
}: SelectHTMLAttributes<HTMLSelectElement> & { label: string }) {
  const id = useId();
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <label htmlFor={id} className="text-muted">
        {label}
      </label>
      <div className="relative">
        <select id={id} className={`${control} appearance-none pr-8`} {...props}>
          {children}
        </select>
        <ChevronDown
          size={15}
          aria-hidden
          className="pointer-events-none absolute top-2 right-2.5 text-muted"
        />
      </div>
    </div>
  );
}

interface TabsProps<T extends string> {
  label: string;
  tabs: readonly T[];
  value: T;
  onChange: (tab: T) => void;
}

export function Tabs<T extends string>({ label, tabs, value, onChange }: TabsProps<T>) {
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    const next = (tabs.indexOf(value) + step + tabs.length) % tabs.length;
    onChange(tabs[next]!);
    (e.currentTarget.children[next] as HTMLElement).focus();
  };
  return (
    <div
      role="tablist"
      aria-label={label}
      onKeyDown={onKeyDown}
      className="flex gap-x-[clamp(8px,calc((100cqw-300px)/5),20px)] border-b border-line px-4"
    >
      {tabs.map((tab) => (
        <button
          key={tab}
          type="button"
          role="tab"
          aria-selected={tab === value}
          tabIndex={tab === value ? 0 : -1}
          onClick={() => onChange(tab)}
          className={`-mb-px h-9 shrink-0 border-b-2 font-medium capitalize ${tab === value ? "border-text" : "border-transparent text-muted hover:text-text"}`}
        >
          {tab}
        </button>
      ))}
    </div>
  );
}

interface SegmentedProps<T extends string> {
  label: string;
  options: readonly T[];
  /** Labels for options whose value is not fit to show. */
  names?: Partial<Record<T, string>>;
  value: T;
  onChange: (value: T) => void;
}

export function Segmented<T extends string>({
  label,
  options,
  names,
  value,
  onChange,
}: SegmentedProps<T>) {
  return (
    <div
      role="group"
      aria-label={label}
      className="flex self-start rounded-lg border border-line bg-canvas p-0.5"
    >
      {options.map((option) => (
        <button
          key={option}
          type="button"
          aria-pressed={option === value}
          onClick={() => onChange(option)}
          className={`h-6.5 rounded-md px-3 font-medium first-letter:uppercase ${option === value ? "bg-raised shadow-sm" : "text-muted hover:text-text"}`}
        >
          {names?.[option] ?? option}
        </button>
      ))}
    </div>
  );
}

export function Switch({
  label,
  checked,
  onChange,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={label}
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={`h-5 w-9 rounded-full p-0.5 transition-colors ${checked ? "bg-accent" : "bg-line-strong"}`}
    >
      <span
        className={`block size-4 rounded-full bg-white shadow-sm transition-transform ${checked ? "translate-x-4" : ""}`}
      />
    </button>
  );
}

export const isMac = navigator.userAgent.includes("Mac");

/** How a keyboard shortcut is written on this system. */
export const shortcut = (key: string) => (isMac ? `⌘${key}` : `Ctrl+${key}`);

/** Whether the keys are held that `shortcut` writes: ⌘ on a Mac, Ctrl everywhere else. */
export const isShortcut = (e: globalThis.KeyboardEvent) =>
  (isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.shiftKey && !e.altKey;

/** The bar on top of every screen. It always has the button that brings the sidebar back. */
export function Toolbar({
  title,
  detail,
  children,
}: {
  title: string;
  detail?: string;
  children?: ReactNode;
}) {
  const [{ sidebar }, update] = usePreferences();
  return (
    <header
      data-tauri-drag-region
      // Without the sidebar, the macOS window buttons sit on top of this bar.
      className={`flex h-12 shrink-0 items-center gap-2 border-b border-line bg-surface pr-3 transition-[padding] duration-200 ${sidebar || !isMac ? "pl-3" : "pl-21"}`}
    >
      <IconButton
        icon={PanelLeft}
        label={`${sidebar ? "Hide" : "Show"} sidebar (${shortcut("B")})`}
        aria-expanded={sidebar}
        onClick={() => update({ sidebar: !sidebar })}
      />
      <div className="pointer-events-none mr-auto flex min-w-0 items-baseline gap-3 pl-1">
        <h2 className="truncate text-[14px] font-semibold">{title}</h2>
        {/* Gives way before the name does. */}
        {detail && (
          <span className="flex-1 truncate text-muted tabular-nums" title={detail}>
            {detail}
          </span>
        )}
      </div>
      {children}
    </header>
  );
}

interface ResizeProps {
  label: string;
  /** The edge of the panel that the handle sits on. */
  edge: "left" | "top";
  size: number;
  min: number;
  max: number;
  onResize: (size: number) => void;
}

/** Lets a panel be resized by dragging, or with the arrow keys. */
export function ResizeHandle({ label, edge, size, min, max, onResize }: ResizeProps) {
  const set = (value: number) => onResize(Math.round(Math.min(Math.max(value, min), max)));
  const horizontal = edge === "left";
  const drag = (e: PointerEvent<HTMLDivElement>) => {
    if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
    const panel = e.currentTarget.parentElement!.getBoundingClientRect();
    set(horizontal ? panel.right - e.clientX : panel.bottom - e.clientY);
  };
  return (
    <div
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation={horizontal ? "vertical" : "horizontal"}
      aria-valuenow={size}
      aria-valuemin={min}
      aria-valuemax={max}
      onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
      onPointerMove={drag}
      onKeyDown={(e) => {
        const step = { ArrowLeft: 20, ArrowUp: 20, ArrowRight: -20, ArrowDown: -20 }[e.key];
        if (step) set(size + step);
      }}
      className={`absolute z-10 transition-colors hover:bg-accent/40 active:bg-accent/60 ${horizontal ? "inset-y-0 -left-0.5 w-1 cursor-col-resize" : "inset-x-0 -top-0.5 h-1 cursor-row-resize"}`}
    />
  );
}

/** A section that folds away, so a list of actions can be scanned without scrolling. */
export function Fold({
  title,
  icon: Icon,
  open,
  onToggle,
  children,
}: {
  title: string;
  icon: LucideIcon;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  return (
    <section className="border-b border-line">
      <h3>
        <button
          type="button"
          aria-expanded={open}
          onClick={onToggle}
          className="flex h-11 w-full items-center gap-3 px-4 font-medium hover:bg-hover"
        >
          <Icon size={15} aria-hidden className="text-muted" />
          {title}
          <ChevronRight
            size={15}
            aria-hidden
            className={`ml-auto text-muted transition-transform ${open ? "rotate-90" : ""}`}
          />
        </button>
      </h3>
      {open && <div className="px-4 pt-1 pb-4">{children}</div>}
    </section>
  );
}

export function Section({
  title,
  action,
  children,
}: {
  title: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3 border-b border-line p-4 last:border-b-0">
      <div className="flex items-center justify-between">
        <h3 className="font-semibold">{title}</h3>
        {action}
      </div>
      {children}
    </section>
  );
}

export function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex min-h-6 items-center justify-between gap-4">
      <span className="shrink-0 text-muted">{label}</span>
      <span className="truncate text-right tabular-nums select-text">{children}</span>
    </div>
  );
}

/** A value to use elsewhere, such as an address or a key. Clicking anywhere on it copies it. */
export function CopyRow({ label, value }: { label: string; value: string }) {
  const copy = useCopy();
  return (
    <button
      type="button"
      aria-label={`Copy ${label}`}
      title={`Copy ${label}`}
      onClick={() => copy(label, value)}
      className="group flex w-full flex-col gap-0.5 rounded-md border border-line bg-canvas px-3 py-2 text-left hover:border-line-strong"
    >
      <span className="flex w-full items-center justify-between text-muted">
        {label}
        <Copy size={13} aria-hidden className="group-hover:text-text" />
      </span>
      <span className="w-full truncate font-mono text-[12px]">{value}</span>
    </button>
  );
}

/** What a network can be next to what a node can be: only some of its nodes run. */
export type Status = NodeStatus | "partly running";

const statusColor: Record<Status, string> = {
  running: "bg-ok",
  "partly running": "border-2 border-ok",
  starting: "bg-warn animate-pulse",
  stopped: "bg-muted/50",
};

export function StatusDot({ status }: { status: Status }) {
  return (
    <span
      role="img"
      aria-label={status}
      title={status}
      className={`size-2 shrink-0 rounded-full ${statusColor[status]}`}
    />
  );
}

/** Fills a list that has nothing to show yet. */
export const Empty = ({ children }: { children: ReactNode }) => (
  <p className="grid h-full place-items-center px-16 text-center break-words text-muted select-text">
    {children}
  </p>
);

const dialogSizes = { small: "w-104", medium: "w-140", large: "w-190" };

interface DialogProps {
  title: string;
  size?: keyof typeof dialogSizes;
  /** Goes before the title, such as a way back. */
  leading?: ReactNode;
  onClose: () => void;
  children: ReactNode;
}

export function Dialog({ title, size = "small", leading, onClose, children }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
    // The browser would focus the close button, because it comes first.
    ref.current?.querySelector<HTMLElement>("input, [data-first]")?.focus();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-label={title}
      onClose={onClose}
      className={`${dialogSizes[size]} rounded-xl border border-line bg-surface p-0 text-text shadow-2xl`}
    >
      <header className="flex h-13 items-center justify-between gap-2 border-b border-line pr-2.5 pl-5">
        {leading && <span className="-ml-2.5">{leading}</span>}
        <h2 className="mr-auto truncate text-[15px] font-semibold">{title}</h2>
        <IconButton icon={X} label="Close" onClick={onClose} />
      </header>
      {children}
    </dialog>
  );
}

interface FormProps {
  submit: string;
  busy: boolean;
  disabled?: boolean;
  danger?: boolean;
  onSubmit: () => void;
}

/** The inside of a dialog that asks for something. */
export function DialogForm({
  submit,
  busy,
  disabled,
  danger,
  onSubmit,
  onCancel,
  children,
}: FormProps & { onCancel: () => void; children: ReactNode }) {
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit();
      }}
    >
      <div className="flex flex-col gap-4 p-5">{children}</div>
      <footer className="flex justify-end gap-2 border-t border-line px-5 py-3">
        <Button onClick={onCancel}>Cancel</Button>
        <Button
          type="submit"
          variant={danger ? "danger" : "primary"}
          busy={busy}
          disabled={disabled}
        >
          {submit}
        </Button>
      </footer>
    </form>
  );
}

export function FormDialog({ title, size, leading, onClose, ...form }: FormProps & DialogProps) {
  return (
    <Dialog title={title} size={size} leading={leading} onClose={onClose}>
      <DialogForm onCancel={onClose} {...form} />
    </Dialog>
  );
}
