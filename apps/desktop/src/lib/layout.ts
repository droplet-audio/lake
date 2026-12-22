// How the window is laid out: whether the rail is open, how wide it is when
// open, and how wide the list of memories is. A per-machine UI preference,
// kept in localStorage like the theme (the library's lake.toml is about memories).

export const RAIL_COLLAPSED = 56;
export const RAIL_MIN_OPEN = 168;
// it first opens where "Droplet" and "Not connected" fit side by side
export const RAIL_DEFAULT_OPEN = 248;
export const RAIL_MAX = 360;
export const LIST_MIN = 260;
export const LIST_MAX = 640;

export interface Layout {
  /** Open shows the names beside the icons; shut is icons only. */
  railOpen: boolean;
  /** The rail's width while open. Kept while it is shut, so it reopens as it was. */
  rail: number;
  list: number;
}

export const DEFAULT_LAYOUT: Layout = { railOpen: false, rail: RAIL_DEFAULT_OPEN, list: 360 };

const clamp = (v: number, min: number, max: number) => Math.round(Math.max(min, Math.min(max, v)));

/** The open rail drags between the narrowest width that fits the names and its limit. */
export function clampRail(px: number): number {
  return clamp(px, RAIL_MIN_OPEN, RAIL_MAX);
}

/** The width the rail takes on screen. */
export function railWidth(layout: Layout): number {
  return layout.railOpen ? layout.rail : RAIL_COLLAPSED;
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
    railOpen: o.railOpen === true,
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
