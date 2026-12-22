import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { placeMenu } from "../lib/menu";
import { strings } from "../strings";
import { CheckIcon } from "./Icons";

export interface MenuEntry {
  id: string;
  label: string;
  run: () => void;
  /** Drawn before the label. */
  icon?: ReactNode;
  /** Something that takes away: drawn in the warning colour, after a line. */
  danger?: boolean;
  /** A choice that is on or off: every entry of such a menu keeps room for the tick. */
  checked?: boolean;
}

interface Props {
  x: number;
  y: number;
  entries: MenuEntry[];
  onClose: () => void;
}

/**
 * Lake's right-click menu. It closes on a choice, Escape, a click anywhere
 * else, a scroll, or when the window loses focus or changes size.
 */
export function ContextMenu({ x, y, entries, onClose }: Props) {
  const ref = useRef<HTMLUListElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos(placeMenu(x, y, r.width, r.height, window.innerWidth, window.innerHeight));
  }, [x, y, entries]);

  // once it is placed and visible, the first choice takes the keyboard
  useEffect(() => {
    if (pos) ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
  }, [pos]);

  useEffect(() => {
    const outside = (e: Event) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        // the menu takes this Escape: what is behind it (a selection, a field) keeps its state
        e.preventDefault();
        onClose();
      }
    };
    document.addEventListener("keydown", escape, true);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("scroll", onClose, true);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("scroll", onClose, true);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  return (
    <ul
      ref={ref}
      className="menu"
      role="menu"
      aria-label={strings.menu.label}
      style={{ left: pos?.left ?? x, top: pos?.top ?? y, visibility: pos ? "visible" : "hidden" }}
      onKeyDown={(e) => {
        if (e.key === "Tab") {
          e.preventDefault();
          onClose();
          return;
        }
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        e.preventDefault();
        const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
        const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
        const next = (at + (e.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length;
        buttons[next]?.focus();
      }}
    >
      {entries.map((entry) => (
        <li key={entry.id} role="none" className={entry.danger && entries.length > 1 ? "menu__split" : undefined}>
          <button
            type="button"
            role={entry.checked === undefined ? "menuitem" : "menuitemcheckbox"}
            aria-checked={entry.checked}
            className={`menu__item${entry.danger ? " menu__item--danger" : ""}`}
            onClick={() => {
              onClose();
              entry.run();
            }}
          >
            {entry.checked !== undefined && <span className="menu__tick">{entry.checked && <CheckIcon />}</span>}
            {entry.icon}
            {entry.label}
          </button>
        </li>
      ))}
    </ul>
  );
}
