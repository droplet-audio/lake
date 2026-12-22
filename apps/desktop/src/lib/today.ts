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
  /** The to-dos already ticked off, by their text. */
  done: string[];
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
      if (!m.done.includes(text)) rest.push({ kind: "action", key: actionKey(m.id, text), memoryId: m.id, text, rule });
    }
  }
  return [...failed, ...rest];
}

/** A memory's to-dos in the order they show: what Lake heard, then what rules added. */
export function todosOf(m: { actions: string[]; needs?: { text: string }[] }): string[] {
  return [...m.actions, ...(m.needs ?? []).map((n) => n.text)];
}

interface Ran {
  memory_id: string | null;
  did: { action: string; ok: boolean }[];
  /** Taken back by the person: it is no longer something a rule did. */
  undone?: boolean;
}

/**
 * What rules did for the day's memories that is not in Needs you already: an
 * entry that only showed something in Needs you is left out, and so are one
 * about another day's memory and one the person took back.
 */
export function doneForYou<T extends Ran>(activity: T[], dayIds: ReadonlySet<string>): T[] {
  return activity.filter(
    (a) => !a.undone && a.memory_id !== null && dayIds.has(a.memory_id) && a.did.some((d) => d.action !== "needs-you.add"),
  );
}

/**
 * True when Undo would leave part of what the rule did: Lake takes back what it
 * added itself, and has no way to reverse what one of the person's scripts did.
 */
export function undoLeavesScript(ran: Ran): boolean {
  return ran.did.some((d) => d.ok && d.action === "script.run");
}
