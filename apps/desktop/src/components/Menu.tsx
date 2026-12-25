import { Check, type LucideIcon } from "lucide-react";
import { Fragment, type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Position } from "../graph";
import { tones } from "../ui";

export interface MenuItem {
  label: string;
  icon: LucideIcon;
  tone?: keyof typeof tones;
  /** For what cannot be undone. */
  danger?: boolean;
  /** For a choice between several. Marks the one that is in use. */
  checked?: boolean;
  run: () => void;
}

interface Props {
  label: string;
  /** Where to open, in screen coordinates. */
  at: Position;
  /** Items in groups, which are drawn with a line between them. */
  groups: MenuItem[][];
  onClose: () => void;
}

/** Space kept between the menu and the edge of the window. */
const MARGIN = 8;

export function Menu({ label, at, groups, onClose }: Props) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(at);
  const close = useRef(onClose);
  close.current = onClose;

  useLayoutEffect(() => {
    const { offsetWidth, offsetHeight } = ref.current!;
    setPosition({
      x: Math.max(MARGIN, Math.min(at.x, window.innerWidth - offsetWidth - MARGIN)),
      y: Math.max(MARGIN, Math.min(at.y, window.innerHeight - offsetHeight - MARGIN)),
    });
  }, [at]);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    ref.current?.focus();
    const onOutside = (e: Event) => {
      const target = e.target as Element;
      // The button that opened the menu closes it with its own click.
      const opener = target.closest?.("[aria-haspopup=menu][aria-expanded=true]");
      if (!opener && !ref.current?.contains(target)) close.current();
    };
    const onBlur = () => close.current();
    // Capturing, because the canvas stops these events from bubbling.
    window.addEventListener("pointerdown", onOutside, true);
    window.addEventListener("wheel", onOutside, true);
    window.addEventListener("blur", onBlur);
    window.addEventListener("resize", onBlur);
    return () => {
      window.removeEventListener("pointerdown", onOutside, true);
      window.removeEventListener("wheel", onOutside, true);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("resize", onBlur);
      before?.focus({ preventScroll: true });
    };
  }, []);

  const onKeyDown = (e: KeyboardEvent) => {
    const items = [...ref.current!.querySelectorAll<HTMLElement>("[role^=menuitem]")];
    const current = items.indexOf(document.activeElement as HTMLElement);
    const targets: Record<string, number> = {
      ArrowDown: (current + 1) % items.length,
      ArrowUp: current <= 0 ? items.length - 1 : current - 1,
      Home: 0,
      End: items.length - 1,
    };
    const target = targets[e.key];
    if (target !== undefined) items[target]?.focus();
    else if (e.key === "Escape" || e.key === "Tab") onClose();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return createPortal(
    <div
      ref={ref}
      role="menu"
      aria-label={label}
      tabIndex={-1}
      style={{ left: position.x, top: position.y }}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
      className="fixed z-50 max-h-[calc(100vh-16px)] w-52 overflow-y-auto rounded-lg border border-line-strong bg-raised p-1 shadow-xl outline-none"
    >
      {groups
        .filter((items) => items.length)
        .map((items, i) => (
          <Fragment key={items[0]!.label}>
            {i > 0 && <div role="separator" className="-mx-1 my-1 h-px bg-line" />}
            {items.map(({ label, icon: Icon, tone, danger, checked, run }) => (
              <button
                key={label}
                type="button"
                role={checked === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={checked}
                tabIndex={-1}
                onPointerMove={(e) => e.currentTarget.focus({ preventScroll: true })}
                onClick={() => {
                  onClose();
                  run();
                }}
                className={`flex h-7.5 w-full items-center gap-2.5 rounded-md px-2 text-left focus:bg-hover focus:outline-none ${danger ? "text-danger" : ""}`}
              >
                <Icon
                  size={15}
                  aria-hidden
                  className={tone ? tones[tone] : danger ? "" : "text-muted"}
                />
                {label}
                {checked && <Check size={15} aria-hidden className="ml-auto" />}
              </button>
            ))}
          </Fragment>
        ))}
    </div>,
    document.body,
  );
}
