// What the Today view shows: the newest day that has memories, sorted by
// label, and the few things in it that still want an answer from the person.

/** The newest local day among the memories, as `dayOf` names it, or null for an empty library. */
export function latestDay<T extends { when: string }>(memories: T[], dayOf: (iso: string) => string): string | null {
  let newest: string | null = null;
  for (const m of memories) if (newest === null || m.when > newest) newest = m.when;
  return newest === null ? null : dayOf(newest);
}

export interface Group<T> {
  /** A label id, or "" for memories Lake is still working on (or could not finish). */
  label: string;
  items: T[];
}

/**
 * One group per label in `order`, then the unfinished ones. A memory sits under
 * the first of its labels in that order, so it is on the page once. Empty groups are left out.
 */
export function groupByLabel<T extends { labels: string[]; status: string }>(items: T[], order: string[]): Group<T>[] {
  const groups = new Map<string, T[]>(order.map((l) => [l, []]));
  const rest: T[] = [];
  for (const m of items) {
    const label = m.status === "done" ? order.find((l) => m.labels.includes(l)) : undefined;
    if (label) groups.get(label)!.push(m);
    else rest.push(m);
  }
  const out: Group<T>[] = [];
  for (const [label, list] of groups) if (list.length > 0) out.push({ label, items: list });
  if (rest.length > 0) out.push({ label: "", items: rest });
  return out;
}

export interface NeedInput {
  id: string;
  status: string;
  /** Things to do that Lake heard in the memory. */
  actions: string[];
  /** What rules put in Needs you for it; `by` is `rule:<id>`. */
  needs: { text: string; by: string }[];
  /** The to-dos already ticked off: the to-do's text, and when (RFC 3339). */
  done: Record<string, string>;
}

export type Need =
  | { kind: "failed"; key: string; memoryId: string }
  /** `rule` is the id of the rule that put it here; null for what Lake heard. */
  | { kind: "action"; key: string; memoryId: string; text: string; rule: string | null };

/** A to-do's key in a list: its memory and its text. */
export function actionKey(memoryId: string, text: string): string {
  return `${memoryId}#${text}`;
}

/**
 * What still wants the person: a memory that failed, then every to-do not
 * ticked off, both those Lake heard and those a rule put here. Failures come
 * first. Voices without a name are not here: people are named when the person
 * wants to, on the memory's page.
 */
export function needsYou(inputs: NeedInput[]): Need[] {
  const failed: Need[] = [];
  const rest: Need[] = [];
  for (const m of inputs) {
    if (m.status === "failed") {
      failed.push({ kind: "failed", key: `${m.id}#failed`, memoryId: m.id });
      continue;
    }
    if (m.status !== "done") continue;
    const todos = [
      ...m.actions.map((text) => ({ text, rule: null as string | null })),
      ...m.needs.map((n) => ({ text: n.text, rule: n.by.replace(/^rule:/, "") })),
    ];
    for (const { text, rule } of todos) {
      if (!(text in m.done)) rest.push({ kind: "action", key: actionKey(m.id, text), memoryId: m.id, text, rule });
    }
  }
  return [...failed, ...rest];
}

/** A memory's to-dos in the order they show: what Lake heard, then what rules added. */
export function todosOf(m: { actions: string[]; needs?: { text: string }[] }): string[] {
  return [...m.actions, ...(m.needs ?? []).map((n) => n.text)];
}

export interface Completed {
  key: string;
  memoryId: string;
  text: string;
  /** When it was ticked off (RFC 3339). */
  at: string;
}

/**
 * The day's to-dos that are ticked off, the latest first: what was in Needs
 * you and is dealt with. A tick on a to-do the memory no longer has is left out.
 */
export function completed(inputs: NeedInput[]): Completed[] {
  const out: Completed[] = [];
  for (const m of inputs) {
    if (m.status !== "done") continue;
    for (const text of new Set(todosOf(m))) {
      const at = m.done[text];
      if (at !== undefined) out.push({ key: actionKey(m.id, text), memoryId: m.id, text, at });
    }
  }
  return out.sort((a, b) => (a.at < b.at ? 1 : a.at > b.at ? -1 : 0));
}

interface Ran {
  did: { action: string; ok: boolean }[];
}

/**
 * True when Undo would leave part of what the rule did: Lake takes back what it
 * added itself, and has no way to reverse what one of the person's scripts did.
 */
export function undoLeavesScript(ran: Ran): boolean {
  return ran.did.some((d) => d.ok && d.action === "script.run");
}
