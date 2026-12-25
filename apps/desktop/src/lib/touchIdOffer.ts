// Lake offers Touch ID for a protected library by itself, once: as the last step of
// protecting it, or after the passphrase opened one that was protected without it. After
// that the box in Settings is the way. That it was offered is a per-machine note, kept in
// localStorage like the theme, by the library's folder.
import type { TouchId } from "../api/types";

const KEY = "lake.touch-id-offered";

function offeredFor(store: Pick<Storage, "getItem">): string[] {
  const kept: unknown = JSON.parse(store.getItem(KEY) ?? "[]");
  return Array.isArray(kept) ? kept.filter((p): p is string => typeof p === "string") : [];
}

/** Whether Touch ID was offered for the library at `path` on this computer before. */
export function wasOffered(path: string, store?: Pick<Storage, "getItem">): boolean {
  try {
    return offeredFor(store ?? localStorage).includes(path);
  } catch {
    // storage may be unavailable or hold something else: then it is offered again
    return false;
  }
}

/** Notes that Touch ID was offered for the library at `path`, whatever the answer was. */
export function markOffered(path: string, store?: Pick<Storage, "getItem" | "setItem">): void {
  try {
    const s = store ?? localStorage;
    let offered: string[] = [];
    try {
      offered = offeredFor(s);
    } catch {
      // what was there is replaced
    }
    if (!offered.includes(path)) s.setItem(KEY, JSON.stringify([...offered, path]));
  } catch {
    // fine: it is offered once more at the next start
  }
}

/** Forgets that Touch ID was offered for the library at `path`: its protection was turned off, and protecting it again offers it again. */
export function forgetOffered(path: string, store?: Pick<Storage, "getItem" | "setItem">): void {
  try {
    const s = store ?? localStorage;
    s.setItem(KEY, JSON.stringify(offeredFor(s).filter((p) => p !== path)));
  } catch {
    // fine: it is then not offered a second time
  }
}

/**
 * Whether to offer Touch ID now that the library is open: a fingerprint could open it on
 * this computer and does not yet, the person did not just use one, and it was not offered
 * before.
 */
export function offersTouchId(touchId: TouchId, openedBy: "passphrase" | "touch_id" | "setup", offered: boolean): boolean {
  return touchId === "off" && openedBy !== "touch_id" && !offered;
}
