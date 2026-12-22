// Picking several memories in a list: a click with Cmd/Ctrl adds or removes
// one, a click with Shift takes everything from the last one clicked to this.

export interface Picked {
  ids: ReadonlySet<string>;
  /** Where a Shift click measures from: the last memory clicked. */
  anchor: string | null;
}

export const NONE: Picked = { ids: new Set(), anchor: null };

/**
 * A Cmd/Ctrl click. The memory already open counts as picked the first time,
 * so opening one and Cmd-clicking another leaves both picked.
 */
export function toggle(picked: Picked, id: string, open: string | null): Picked {
  const ids = new Set(picked.ids);
  if (ids.size === 0 && open && open !== id) ids.add(open);
  if (ids.has(id)) ids.delete(id);
  else ids.add(id);
  return { ids, anchor: id };
}

/** A Shift click: every memory from the anchor (or the one open) to this one, as the list shows them. */
export function range(picked: Picked, ordered: readonly string[], id: string, open: string | null): Picked {
  const from = picked.anchor ?? open ?? id;
  const a = ordered.indexOf(from);
  const b = ordered.indexOf(id);
  if (a < 0 || b < 0) return { ids: new Set([id]), anchor: id };
  return { ids: new Set(ordered.slice(Math.min(a, b), Math.max(a, b) + 1)), anchor: from };
}

/** What is left of the pick once the list changed: a memory no longer shown is no longer picked. */
export function still(picked: Picked, ordered: readonly string[]): Picked {
  if (picked.ids.size === 0) return picked;
  const shown = new Set(ordered);
  const ids = new Set([...picked.ids].filter((id) => shown.has(id)));
  if (ids.size === picked.ids.size) return picked;
  return { ids, anchor: picked.anchor && shown.has(picked.anchor) ? picked.anchor : null };
}

/**
 * What a right click on a memory acts on: all the picked ones when it is one
 * of them, otherwise that memory alone.
 */
export function targets(picked: Picked, id: string): string[] {
  return picked.ids.has(id) ? [...picked.ids] : [id];
}
