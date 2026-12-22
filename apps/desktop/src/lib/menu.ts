// What Lake's own right-click menu offers for the thing under the pointer.
// The webview's menu ("Reload", "Inspect Element") is never shown; where
// there is nothing to offer, a right click does nothing.

export type MenuItem = "copy" | "open" | "reveal" | "copyTitle";

export interface MenuTarget {
  /** A text field: the system's own menu (cut, paste, spelling) stays. */
  editable: boolean;
  /** Text is selected. */
  selection: boolean;
  /** The pointer is on a memory: a row, a card, a to-do. */
  memory: boolean;
}

/** `null` leaves the system's menu alone; an empty list shows no menu. */
export function menuFor(t: MenuTarget): MenuItem[] | null {
  if (t.editable) return null;
  const items: MenuItem[] = [];
  if (t.selection) items.push("copy");
  if (t.memory) items.push("open", "copyTitle", "reveal");
  return items;
}

/** Keeps a menu of this size inside the window, like a system menu does. */
export function placeMenu(
  x: number, y: number, width: number, height: number, winWidth: number, winHeight: number, margin = 6,
): { left: number; top: number } {
  return {
    left: Math.max(margin, Math.min(x, winWidth - width - margin)),
    top: Math.max(margin, Math.min(y, winHeight - height - margin)),
  };
}
