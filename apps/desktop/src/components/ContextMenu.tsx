import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { placeMenu } from "../lib/menu";
import { strings } from "../strings";

export interface MenuEntry {
  id: string;
  label: string;
  run: () => void;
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
      if (e.key === "Escape") onClose();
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
        <li key={entry.id} role="none">
          <button
            type="button"
            role="menuitem"
            className="menu__item"
            onClick={() => {
              onClose();
              entry.run();
            }}
          >
            {entry.label}
          </button>
        </li>
      ))}
    </ul>
  );
}
