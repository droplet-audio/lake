// The widths of the three resizable parts of the window: the rail, the list of
// memories. A per-machine UI preference, kept in
// localStorage like the theme (the library's lake.toml is about memories).

export const RAIL_COLLAPSED = 56;
export const RAIL_MIN_OPEN = 168;
export const RAIL_MAX = 280;
export const LIST_MIN = 260;
export const LIST_MAX = 640;

export interface Layout {
  rail: number;
  list: number;
}

export const DEFAULT_LAYOUT: Layout = { rail: RAIL_COLLAPSED, list: 360 };

const clamp = (v: number, min: number, max: number) => Math.round(Math.max(min, Math.min(max, v)));

/** While it is dragged the rail follows the pointer, anywhere from shut to its limit. */
export function dragRail(px: number): number {
  return clamp(px, RAIL_COLLAPSED, RAIL_MAX);
}

/** 0 for the shut rail, 1 once the names fit: how far the names have faded in. */
export function railOpenness(px: number): number {
  return Math.max(0, Math.min(1, (px - RAIL_COLLAPSED) / (RAIL_MIN_OPEN - RAIL_COLLAPSED)));
}

/**
 * Where the rail comes to rest when it is let go. It has two states: narrower
 * than halfway to its open width it shuts (icons only); wider, it opens with
 * names and keeps the width it was dragged to, up to its limit.
 */
export function clampRail(px: number): number {
  if (px < (RAIL_COLLAPSED + RAIL_MIN_OPEN) / 2) return RAIL_COLLAPSED;
  return clamp(px, RAIL_MIN_OPEN, RAIL_MAX);
}

export function railCollapsed(px: number): boolean {
  return px <= RAIL_COLLAPSED;
}

/** What a double click on the rail's divider does: open it, or shut it. */
export function toggleRail(px: number): number {
  return railCollapsed(px) ? RAIL_MIN_OPEN : RAIL_COLLAPSED;
}

export function clampList(px: number): number {
  return clamp(px, LIST_MIN, LIST_MAX);
}

/** Reads a stored layout; anything missing, broken or out of range falls back to a usable width. */
export function parseLayout(text: string | null): Layout {
  let raw: unknown = null;
  try {
    raw = text ? JSON.parse(text) : null;
  } catch {
    raw = null;
  }
  const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const num = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) ? v : fallback);
  return {
    rail: clampRail(num(o.rail, DEFAULT_LAYOUT.rail)),
    list: clampList(num(o.list, DEFAULT_LAYOUT.list)),
  };
}

const KEY = "lake.layout";

export function loadLayout(): Layout {
  try {
    return parseLayout(localStorage.getItem(KEY));
  } catch {
    return { ...DEFAULT_LAYOUT };
  }
}

export function saveLayout(layout: Layout): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(layout));
  } catch {
    // fine: the widths last for this session
  }
}
