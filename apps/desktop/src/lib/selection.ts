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

/** The memory to show once `going` are deleted: the open one if it stays, else its nearest neighbour that does, the next one first. */
export function afterDelete(ordered: readonly string[], open: string | null, going: ReadonlySet<string>): string | null {
  if (!open || !going.has(open)) return open;
  const i = ordered.indexOf(open);
  return ordered.slice(i + 1).find((id) => !going.has(id)) ?? ordered.slice(0, Math.max(i, 0)).reverse().find((id) => !going.has(id)) ?? null;
}

/**
 * Deletes memories one after another and says which are gone. It stops at the
 * first that fails and hands back what that one threw.
 * The open memory steps aside before it is deleted, so nothing asks for a
 * memory that is no longer there, and comes back if it could not be deleted.
 */
export async function deleteEach(
  ids: readonly string[],
  ordered: readonly string[],
  open: string | null,
  remove: (id: string) => Promise<void>,
  show: (id: string | null) => void,
): Promise<{ gone: string[]; error?: unknown }> {
  const next = afterDelete(ordered, open, new Set(ids));
  if (next !== open) show(next);
  const gone: string[] = [];
  let error: unknown;
  try {
    for (const id of ids) {
      await remove(id);
      gone.push(id);
    }
  } catch (e) {
    error = e;
  }
  if (next !== open && open && !gone.includes(open)) show(open);
  return error === undefined ? { gone } : { gone, error };
}
