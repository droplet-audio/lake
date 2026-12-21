// Which to-dos the person ticked off. Kept on this computer (localStorage),
// like the theme: nothing in the library changes when a box is ticked.

const KEY = "lake.done";

export function loadDone(): Set<string> {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return new Set(Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

export function saveDone(done: ReadonlySet<string>): void {
  try {
    localStorage.setItem(KEY, JSON.stringify([...done]));
  } catch {
    // fine: the ticks last for this session
  }
}
