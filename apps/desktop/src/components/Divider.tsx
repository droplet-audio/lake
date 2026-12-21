import { useRef } from "react";

interface Props {
  /** What it resizes, for a screen reader. */
  label: string;
  /** The width now, in px, of the part on the divider's left (or right, with `flip`). */
  value: number;
  min: number;
  max: number;
  /** Turns any dragged width into one that is allowed. */
  clamp: (px: number) => number;
  onChange: (px: number) => void;
  /** A double click (or Enter): back to the usual width, or open/shut for the rail. */
  onReset: () => void;
  /** The resized part is on the right of the divider. */
  flip?: boolean;
}

const STEP = 16;

/** A thin line between two parts of the window that drags to resize them. */
export function Divider({ label, value, min, max, clamp, onChange, onReset, flip }: Props) {
  const drag = useRef<{ x: number; from: number } | null>(null);
  const sign = flip ? -1 : 1;
  return (
    <div
      className="divider"
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      tabIndex={0}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = { x: e.clientX, from: value };
        e.currentTarget.classList.add("divider--dragging");
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const next = clamp(d.from + sign * (e.clientX - d.x));
        if (next !== value) onChange(next);
      }}
      onPointerUp={(e) => {
        drag.current = null;
        e.currentTarget.classList.remove("divider--dragging");
      }}
      onPointerCancel={(e) => {
        drag.current = null;
        e.currentTarget.classList.remove("divider--dragging");
      }}
      onDoubleClick={onReset}
      onKeyDown={(e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          // one press always moves: from the shut rail a single step would snap straight back
          const dir = (e.key === "ArrowRight" ? 1 : -1) * sign;
          let next = value;
          for (let by = STEP; next === value && by <= max - min; by += STEP) next = clamp(value + dir * by);
          if (next !== value) onChange(next);
        } else if (e.key === "Enter") {
          e.preventDefault();
          onReset();
        }
      }}
    />
  );
}
