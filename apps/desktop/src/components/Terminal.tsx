import { FitAddon } from "@xterm/addon-fit";
import { type ITheme, Terminal as Xterm } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef } from "react";
import { openTerminal } from "../api";
import { isMac } from "../ui";

/** The current value of a theme colour, in a form the terminal understands. */
function color(probe: HTMLElement, name: string) {
  probe.style.color = `var(--${name})`;
  return getComputedStyle(probe).color;
}

function readTheme(probe: HTMLElement): ITheme {
  const text = color(probe, "text");
  return {
    background: color(probe, "canvas"),
    foreground: text,
    cursor: text,
    cursorAccent: color(probe, "canvas"),
    selectionBackground: color(probe, "line-strong"),
    red: color(probe, "danger"),
    green: color(probe, "ok"),
    yellow: color(probe, "warn"),
    blue: color(probe, "accent"),
    magenta: color(probe, "lnd"),
    cyan: color(probe, "cln"),
  };
}

export default function Terminal({
  network,
  node,
  active,
}: {
  network: string;
  node: string;
  active: boolean;
}) {
  const view = useRef<HTMLDivElement>(null);
  const probe = useRef<HTMLSpanElement>(null);
  const xterm = useRef<Xterm>(null);

  useEffect(() => {
    if (!view.current || !probe.current) return;
    const colors = probe.current;
    const term = new Xterm({
      fontFamily: "ui-monospace, 'SF Mono', Menlo, 'Cascadia Code', monospace",
      fontSize: 12.5,
      lineHeight: 1.25,
      cursorBlink: true,
      theme: readTheme(colors),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(view.current);
    xterm.current = term;

    const session = openTerminal(
      network,
      node,
      (chunk) =>
        chunk.length
          ? term.write(chunk)
          : term.write("\r\n\x1b[2mSession ended. Close this tab to open a new one.\x1b[0m\r\n"),
      (e) => term.write(`\r\n${String(e)}\r\n`),
    );
    term.onData(session.write);
    // Ctrl+C belongs to the shell. macOS copies with ⌘C by itself, and pasting works everywhere.
    term.attachCustomKeyEventHandler((e) => {
      if (isMac || !e.ctrlKey || !e.shiftKey || e.code !== "KeyC") return true;
      e.preventDefault();
      if (e.type === "keydown" && term.hasSelection()) {
        void navigator.clipboard.writeText(term.getSelection());
      }
      return false;
    });
    term.onResize(({ cols, rows }) => session.resize(cols, rows));

    const resized = new ResizeObserver(([entry]) => {
      // A hidden tab has no size. Fitting to that would wrap every line at two columns.
      if (entry?.contentRect.width) fit.fit();
    });
    resized.observe(view.current);
    const recolor = () => {
      term.options.theme = readTheme(colors);
    };
    const themed = new MutationObserver(recolor);
    themed.observe(document.documentElement, { attributeFilter: ["data-theme"] });
    const system = matchMedia("(prefers-color-scheme: dark)");
    system.addEventListener("change", recolor);
    return () => {
      system.removeEventListener("change", recolor);
      themed.disconnect();
      resized.disconnect();
      session.close();
      term.dispose();
    };
  }, [network, node]);

  useEffect(() => {
    if (active) xterm.current?.focus();
  }, [active]);

  return (
    <>
      <span ref={probe} hidden />
      <div className="h-full py-2 pl-3">
        <div ref={view} className="h-full" />
      </div>
    </>
  );
}
