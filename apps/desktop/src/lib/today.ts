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
  labels: string[];
  /** Things to do that Lake heard in the memory. */
  actions: string[];
  /** The passage that made it a reminder, when Lake has one. */
  reminder: string | null;
  /** Voices in it that have no name yet. */
  newVoices: { id: string; talk_ms: number }[];
}

export type Need =
  | { kind: "failed"; key: string; memoryId: string }
  | { kind: "action"; key: string; memoryId: string; text: string }
  | { kind: "reminder"; key: string; memoryId: string; text: string | null }
  | { kind: "voice"; key: string; memoryId: string; talk_ms: number };

/** The key an action is ticked off under; the memory page and Today share it. */
export function actionKey(memoryId: string, text: string): string {
  return `${memoryId}#${text}`;
}

/**
 * What still wants the person: a memory that failed, every action not ticked
 * off, a reminder with no action of its own, and a voice with no name. Items
 * the person marked done are left out. Failures come first.
 */
export function needsYou(inputs: NeedInput[], done: ReadonlySet<string>): Need[] {
  const failed: Need[] = [];
  const rest: Need[] = [];
  for (const m of inputs) {
    if (m.status === "failed") {
      failed.push({ kind: "failed", key: `${m.id}#failed`, memoryId: m.id });
      continue;
    }
    if (m.status !== "done") continue;
    for (const text of m.actions) {
      const key = actionKey(m.id, text);
      if (!done.has(key)) rest.push({ kind: "action", key, memoryId: m.id, text });
    }
    if (m.actions.length === 0 && m.labels.includes("reminder")) {
      const key = `${m.id}#reminder`;
      if (!done.has(key)) rest.push({ kind: "reminder", key, memoryId: m.id, text: m.reminder });
    }
    for (const v of m.newVoices) {
      const key = `${m.id}#voice:${v.id}`;
      if (!done.has(key)) rest.push({ kind: "voice", key, memoryId: m.id, talk_ms: v.talk_ms });
    }
  }
  return [...failed, ...rest];
}
