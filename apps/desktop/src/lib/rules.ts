// How a plain rule reads on the Rules page and in the builder: each test as a
// lead-in and its values, each action as a few words. The wording itself is
// in strings.ts; this decides which wording goes with what.
import type { SimpleAct, SimpleCond, SimpleRule } from "../api/types.ts";
import { strings } from "../strings.ts";

/** How the builder asks for a test's value. */
export type CondInput = "label" | "phrases" | "text" | "minutes" | "source";
/** What a test can be about, and what can be asked of each: `ops` in the order offered. */
export const SUBJECTS: { field: string; input: CondInput; ops: string[] }[] = [
  { field: "text", input: "phrases", ops: ["any_of", "all_of", "none_of"] },
  { field: "labels", input: "label", ops: ["has"] },
  { field: "tags", input: "text", ops: ["has"] },
  { field: "duration", input: "minutes", ops: ["gt", "lt"] },
  { field: "source", input: "source", ops: ["is"] },
];

/** What the builder offers to do: `arg` is the one thing the action is handed. */
export type ActInput = "none" | "label" | "text" | "script" | "prompt" | "notion";
export const ACT_KINDS: { action: string; arg: string; input: ActInput }[] = [
  { action: "needs-you.add", arg: "", input: "none" },
  { action: "label.add", arg: "label", input: "label" },
  { action: "note.append", arg: "note", input: "text" },
  { action: "tag.add", arg: "tag", input: "text" },
  { action: "script.run", arg: "script", input: "script" },
  { action: "anthropic.ask", arg: "prompt", input: "prompt" },
  { action: "openai.ask", arg: "prompt", input: "prompt" },
  { action: "notion.create-page", arg: "database", input: "notion" },
];

/** What a step makes, by the name the steps below use for it. */
export const MAKES: Record<string, string> = { "anthropic.ask": "report", "openai.ask": "report", "notion.create-page": "page" };

/** The steps that ask a model, with the name people know it by. */
export const ASKERS: Record<string, string> = { "anthropic.ask": "Claude", "openai.ask": "ChatGPT" };

/** Who fills the fields a step leaves open: the model that wrote the report above it, else Claude. */
export function filler(then: { action: string }[], step: number): string {
  const asked = then.slice(0, step).filter((a) => a.action in ASKERS);
  return ASKERS[asked[asked.length - 1]?.action] ?? ASKERS["anthropic.ask"];
}

/** A value's `by` when a model filled it. */
export const byModel = (by: string | undefined): string | null => Object.values(ASKERS).find((name) => name.toLowerCase() === by) ?? null;

/** What a prompt or a field can take from the memory. `field` ones are short enough for a field. */
export const MEMORY_CHIPS: { name: "text" | "title" | "aboutMe"; chip: string; field: boolean }[] = [
  { name: "title", chip: "{{ title }}", field: true },
  { name: "text", chip: "{{ text }}", field: true },
  { name: "aboutMe", chip: "{{ about_me }}", field: false },
];

export type FieldHow = "claude" | "always" | "memory" | "empty";

/** Who fills a field, from what the rule says about it. */
export function fieldHow(field: { always?: string; empty?: boolean } | undefined): FieldHow {
  if (!field) return "claude";
  if (field.empty) return "empty";
  return MEMORY_CHIPS.some((m) => m.field && m.chip === field.always) ? "memory" : "always";
}

/**
 * The steps with their results joined up, so nobody has to: each step that
 * makes something gets a name (`into`), and a Notion page takes its text, its
 * name and its fields from the report above it, or from what was said.
 */
export function wire(then: SimpleAct[]): SimpleAct[] {
  const taken = new Set<string>();
  let report = "";
  return then.map((a) => {
    const base = MAKES[a.action];
    if (!base) return a;
    const args = { ...a.args };
    let name = args.into && !taken.has(args.into) ? args.into : base;
    for (let n = 2; taken.has(name); n++) name = `${base}${n}`;
    taken.add(name);
    args.into = name;
    if (a.action === "notion.create-page") {
      args.content = report ? `{{ ${report} }}` : "{{ text }}";
      args.title = report ? `{{ ${report}.title }}` : "{{ title }}";
      if (report) args.fill_from = report;
      else delete args.fill_from;
      if (!(args.fill_hint ?? "").trim()) delete args.fill_hint;
      return { ...a, args, flags: { ...a.flags, ask_first: a.flags?.ask_first !== false } };
    }
    if (a.action in ASKERS) report = name;
    return { ...a, args };
  });
}

export interface Chip {
  text: string;
  /** A label's id, when the chip names one: it wears the label's colour. */
  label?: string;
}

export interface Said {
  lead: string;
  chips: Chip[];
}

type Names = { id: string; name: string }[];

/** `5m` as "5 minutes", `90s` as "90 seconds"; anything else as written. */
export function spokenLength(value: string): string {
  const t = strings.rules;
  const m = /^(\d+)(s|m|h)?$/.exec(value.trim());
  if (!m) return value;
  const n = Number(m[1]);
  return m[2] === "m" ? t.minutes(n) : m[2] === "h" ? t.hours(n) : t.seconds(n);
}

/** One test in words: "The label is" + [Reminder]. */
export function sayCond(c: SimpleCond, labels: Names): Said {
  const t = strings.rules;
  const subject = t.subjects[c.field];
  const verb = t.verbs[`${c.field}.${c.op}`];
  const lead = subject && verb ? `${subject} ${verb}` : `${c.field} ${c.op.replace(/_/g, " ")}`;
  const chips = c.values.map((v): Chip => {
    if (c.field === "labels") return { text: labels.find((l) => l.id === v)?.name ?? v, label: v };
    if (c.field === "text" || c.field === "title") return { text: t.quoted(v) };
    if (c.field === "duration") return { text: spokenLength(v) };
    if (c.field === "source") return { text: t.sources[v] ?? v };
    return { text: v };
  });
  return { lead, chips };
}

/** One action in words: "Add to the note “Reading list”". */
export function sayAct(a: SimpleAct, labels: Names, pluginTitle?: string | null): string {
  const t = strings.rules;
  const arg = (name: string) => a.args[name] ?? "";
  switch (a.action) {
    case "needs-you.add":
      return arg("text") ? t.acts.needsText(arg("text")) : t.acts.needs;
    case "label.add":
      return t.acts.label(labels.find((l) => l.id === arg("label"))?.name ?? arg("label"));
    case "note.append":
      return t.acts.note(arg("note"));
    case "tag.add":
      return t.acts.tag(arg("tag"));
    case "script.run":
      return t.acts.script(arg("script"));
    case "anthropic.ask":
    case "openai.ask":
      return a.flags?.search ? t.acts.askSearch(ASKERS[a.action]) : t.acts.ask(ASKERS[a.action]);
    case "notion.create-page":
      return t.acts.notion;
    default:
      return pluginTitle ?? t.core[a.action] ?? a.action;
  }
}

/** A rule's actions as one phrase: "Tag it idea and add to the note “Ideas”". */
export function sayThen(then: SimpleAct[], labels: Names): string {
  const parts = then.map((a) => sayAct(a, labels));
  const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);
  return [parts[0] ?? "", ...parts.slice(1).map(lower)].filter(Boolean).join(strings.rules.and);
}

/**
 * True when the groups need brackets to be read right: there is an "or", and a
 * group on one side of it holds more than one test.
 */
export function needsBrackets(groups: SimpleCond[][]): boolean {
  return groups.length > 1 && groups.some((g) => g.length > 1);
}

/** The name a rule gets when the person gives none: what it does, in a few words. */
export function suggestTitle(rule: SimpleRule, labels: Names): string {
  const t = strings.rules;
  const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);
  const brackets = needsBrackets(rule.groups);
  let first = true;
  const when = rule.groups
    .map((g) => {
      const said = g
        .map((c) => {
          const { lead, chips } = sayCond(c, labels);
          const text = `${first ? lead : lower(lead)} ${chips.map((x) => x.text).join(", ")}`;
          first = false;
          return text;
        })
        .join(t.and);
      return brackets && g.length > 1 ? `(${said})` : said;
    })
    .join(t.or);
  const then = sayThen(rule.then, labels);
  return when ? t.titleOf(when, then) : then;
}

/** What is still missing before a rule can be saved; null when nothing is. */
export function missing(rule: SimpleRule): string | null {
  const t = strings.rules;
  if (rule.then.length === 0) return t.needsAction;
  for (const c of rule.groups.flat()) if (c.values.every((v) => v.trim() === "")) return t.needsValue;
  for (const a of rule.then) {
    const kind = ACT_KINDS.find((k) => k.action === a.action);
    if (kind && kind.arg && !(a.args[kind.arg] ?? "").trim()) return t.needsValue;
  }
  return null;
}

/** "buy, we are out of" as the phrases it lists. */
export function phrasesOf(text: string): string[] {
  return text
    .split(",")
    .map((p) => p.trim())
    .filter(Boolean);
}

/** How a test joins the one before it. "and" binds tighter than "or". */
export type Join = "and" | "or";

/** Tests in a row, each joined to the one before, as groups: a new group starts at every "or". */
export function toGroups<T>(rows: { join: Join; cond: T }[]): T[][] {
  const groups: T[][] = [];
  rows.forEach((r, i) => {
    if (i === 0 || r.join === "or") groups.push([]);
    groups[groups.length - 1].push(r.cond);
  });
  return groups;
}

/** Groups as a row of tests: the first of each later group joins with "or", the rest with "and". */
export function fromGroups<T>(groups: T[][]): { join: Join; cond: T }[] {
  return groups.flatMap((g, n) => g.map((cond, i): { join: Join; cond: T } => ({ join: n > 0 && i === 0 ? "or" : "and", cond })));
}
