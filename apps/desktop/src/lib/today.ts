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
  needs: { text: string; by: string; ask?: Ask }[];
  /** The to-dos already ticked off: the to-do's text, and when (RFC 3339). */
  done: Record<string, string>;
}

/** A step of a rule that stopped for the person: why, which rule, which step (from 1). */
export interface Ask {
  kind: "approve" | "failed" | "unknown" | "edited" | "setup" | "cap";
  rule: string;
  step: number;
  connection?: string;
  reach?: "own" | "others";
}

export type Need =
  | { kind: "failed"; key: string; memoryId: string }
  /** `rule` is the id of the rule that put it here; null for what Lake heard. `ask` when a step of that rule waits for an answer. */
  | { kind: "action"; key: string; memoryId: string; text: string; rule: string | null; ask?: Ask };

/** A step waiting for a yes is ticked "Don't ask again" from the start only when it stays in the person's own space. */
export function stopAskingByDefault(ask: Ask): boolean {
  return ask.kind === "approve" && ask.reach === "own";
}

/** A value as the card shows it: text as it is, anything else as JSON, nothing for an empty one. */
export function showValue(value: unknown): string {
  if (value === null || value === undefined) return "";
  return typeof value === "string" ? value : JSON.stringify(value);
}

/** What the person typed, as the value to send: a number or true/false when the old value was one and the text still reads as one. */
export function typedValue(text: string, was: unknown): unknown {
  const t = text.trim();
  if (t === "") return null;
  if (typeof was === "number" && t !== "" && Number.isFinite(Number(t))) return Number(t);
  if (typeof was === "boolean" && (t === "true" || t === "false")) return t === "true";
  return text;
}

/** A to-do's key in a list: its memory and its text. */
export function actionKey(memoryId: string, text: string): string {
  return `${memoryId}#${text}`;
}

/**
 * What still wants the person: a memory that failed, then every to-do not
 * ticked off, both those Lake heard and those a rule put here. Failures come
 * first, then steps of rules that wait for an answer. Voices without a name are not here: people are named when the person
 * wants to, on the memory's page.
 */
export function needsYou(inputs: NeedInput[]): Need[] {
  const failed: Need[] = [];
  const asking: Need[] = [];
  const rest: Need[] = [];
  for (const m of inputs) {
    if (m.status === "failed") {
      failed.push({ kind: "failed", key: `${m.id}#failed`, memoryId: m.id });
      continue;
    }
    if (m.status !== "done") continue;
    const todos = [
      ...m.actions.map((text) => ({ text, rule: null as string | null, ask: undefined as Ask | undefined })),
      ...m.needs.map((n) => ({ text: n.text, rule: n.by.replace(/^rule:/, ""), ask: n.ask })),
    ];
    for (const { text, rule, ask } of todos) {
      if (text in m.done) continue;
      const need: Need = { kind: "action", key: actionKey(m.id, text), memoryId: m.id, text, rule, ...(ask ? { ask } : {}) };
      (ask ? asking : rest).push(need);
    }
  }
  return [...failed, ...asking, ...rest];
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
