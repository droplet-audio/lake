import { Fragment, useCallback, useEffect, useMemo, useState } from "react";
import type { LabelInfo, LakeApi, PluginList, RuleActivity, RuleListing, RuleView, SimpleField, SimpleRule } from "../api/types";
import { dayKey, dayLabel, errorMessage, formatTime } from "../lib/format";
import { runsByDay } from "../lib/runs";
import { ACT_KINDS, ASKERS, SUBJECTS, freshName, fromGroups, madeNames, missing, needsBrackets, phrasesOf, sayCond, sayThen, suggestTitle, takes, toGroups, use, wire, type Join } from "../lib/rules";
import { ActionPicker } from "./ActionPicker";
import { MakesChip, PromptStep, type Made } from "./RuleSteps";
import { TryRule } from "./TryRule";
import { undoLeavesScript } from "../lib/today";
import { PlusIcon } from "./Icons";
import { ValueTable } from "./StepCard";
import { strings } from "../strings";

interface Props {
  api: LakeApi;
  labels: LabelInfo[];
  onReveal: (path: string) => void;
  onError: (e: unknown) => void;
  /** A label was made here: the rail and the pickers need the new list. */
  onLabelsChanged: () => void;
  /** Open a memory a rule acted on. */
  onOpen: (id: string) => void;
  /** Take back what a rule did to a memory. */
  onUndo: (memoryId: string, rule: string) => Promise<void>;
}

/** How many runs the table shows before "Show older". */
const RUNS_SHOWN = 20;
const RUNS_ASKED = 100;

const NEW_LABEL = "\u0000new";
const LIST_OPS = ["in", "has_any", "has_all", "any_of", "all_of", "none_of"];

/** A test as the form holds it: how it joins the one before, and `text`, what was typed or picked. */
interface CondRow {
  join: Join;
  field: string;
  op: string;
  text: string;
}
/** An action as the form holds it; `fresh` is the name of a label to make. */
interface ActRow {
  action: string;
  /** The other things the action was handed, kept as they were. */
  args: Record<string, string>;
  value: string;
  fresh: string;
  flags: Record<string, boolean>;
  fields: Record<string, SimpleField>;
}
const newAct = (action: string): ActRow => ({ action, args: {}, value: "", fresh: "", flags: {}, fields: {} });
interface Draft {
  id: string;
  title: string;
  conds: CondRow[];
  then: ActRow[];
}

const inputOf = (field: string) => SUBJECTS.find((k) => k.field === field)?.input ?? "phrases";
const START: Record<string, string> = { source: "droplet" };
const newCond = (join: Join, field: string): CondRow => ({
  join,
  field,
  op: SUBJECTS.find((k) => k.field === field)?.ops[0] ?? "",
  text: START[field] ?? "",
});
const argOf = (action: string) => ACT_KINDS.find((k) => k.action === action)?.arg ?? "";

function toDraft(rule: SimpleRule | null): Draft {
  if (!rule) {
    return { id: "", title: "", conds: [newCond("and", "text")], then: [newAct("needs-you.add")] };
  }
  return {
    id: rule.id,
    title: rule.title,
    conds: fromGroups(rule.groups).map(({ join, cond: c }) => ({
      join,
      field: c.field,
      op: c.op,
      text: inputOf(c.field) === "minutes" ? (c.values[0] ?? "").replace(/m$/, "") : c.values.join(", "),
    })),
    then: rule.then.map((a) => ({ action: a.action, args: a.args, value: a.args[argOf(a.action)] ?? "", fresh: "", flags: a.flags ?? {}, fields: a.fields ?? {} })),
  };
}

/** The rule a draft stands for. A label still to be made is named by `made`. */
function toRule(draft: Draft, made: ReadonlyMap<string, string>): SimpleRule {
  const rows = draft.conds.map((c) => {
    const input = inputOf(c.field);
    const values = input === "minutes" ? [`${c.text.trim()}m`] : LIST_OPS.includes(c.op) ? phrasesOf(c.text) : [c.text.trim()];
    return { join: c.join, cond: { field: c.field, op: c.op, values } };
  });
  return {
    id: draft.id,
    title: draft.title.trim(),
    groups: toGroups(rows),
    then: wire(
      draft.then.map((a) => {
        const arg = argOf(a.action);
        const value = a.value === NEW_LABEL ? (made.get(a.fresh.trim()) ?? a.fresh.trim()) : a.value.trim();
        const more = { ...(Object.keys(a.flags).length > 0 && { flags: a.flags }), ...(Object.keys(a.fields).length > 0 && { fields: a.fields }) };
        // a step that uses a response keeps which one in its args as they are
        const fills = arg && ACT_KINDS.find((k) => k.action === a.action)?.input !== "above";
        return { action: a.action, args: fills ? { ...a.args, [arg]: value } : a.args, ...more };
      }),
    ),
  };
}

interface EditorProps {
  api: Pick<LakeApi, "connectionChoices" | "listPrompts" | "savePrompt" | "removePrompt" | "listMemories" | "tryRule">;
  rule: SimpleRule | null;
  labels: LabelInfo[];
  scripts: string[];
  onSave: (draft: Draft) => Promise<void>;
  onCancel: () => void;
  onDelete?: () => void;
}

/** The builder: tests, actions and a name, each a row of plain choices. */
function Editor({ api, rule, labels, scripts, onSave, onCancel, onDelete }: EditorProps) {
  const t = strings.rules;
  const [draft, setDraft] = useState(() => toDraft(rule));
  const [saving, setSaving] = useState(false);
  const [trying, setTrying] = useState(false);
  const [initial] = useState(() => JSON.stringify(toDraft(rule)));
  const [error, setError] = useState<string | null>(null);
  const setCond = (i: number, patch: Partial<CondRow>) =>
    setDraft((d) => ({ ...d, conds: d.conds.map((c, n) => (n === i ? { ...c, ...patch } : c)) }));
  const setAct = (i: number, patch: Partial<ActRow>) =>
    setDraft((d) => ({ ...d, then: d.then.map((a, n) => (n === i ? { ...a, ...patch } : a)) }));
  const asRule = toRule(draft, new Map());
  const lacks = missing(asRule) ?? (draft.then.some((a) => a.value === NEW_LABEL && !a.fresh.trim()) ? t.needsValue : null);
  const suggested = lacks ? "" : suggestTitle(asRule, labels);
  const bracketed = needsBrackets(asRule.groups);
  // what each step makes: the name the steps below use, and how it reads
  const shown = madeNames(asRule.then);
  const made = asRule.then.map((a, n): Made | null => (shown[n] ? { name: a.args.into ?? "", shown: shown[n] } : null));
  const madeAbove = (i: number) => made.slice(0, i).filter((m): m is Made => m !== null);
  // the step whose action is being picked; "new" for one being added
  const [picking, setPicking] = useState<number | "new" | null>(null);
  const picked = (action: string | null) => {
    const at = picking;
    setPicking(null);
    if (action === null || at === null) return;
    setDraft((d) => {
      // what the step makes is named once, so steps that use it keep their choice when another step goes
      const into = freshName(d.then, action);
      const act: ActRow = { ...newAct(action), args: into ? { into } : {} };
      return { ...d, then: at === "new" ? [...d.then, act] : d.then.map((a, n) => (n === at ? act : a)) };
    });
  };
  const save = () => {
    setSaving(true);
    setError(null);
    onSave({ ...draft, title: draft.title.trim() || suggested })
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setSaving(false));
  };
  return (
    <form
      className="builder"
      aria-label={rule ? t.editing : t.creating}
      onSubmit={(e) => {
        e.preventDefault();
        if (!lacks) save();
      }}
    >
      <div className="builder__part">
        <div className="builder__head">
          <span className="rule__word">{t.when}</span>
          {draft.conds.length === 0 && <span className="builder__always">{t.always}</span>}
        </div>
        {draft.conds.map((c, i) => {
          const subject = SUBJECTS.find((k) => k.field === c.field);
          const input = inputOf(c.field);
          const ops = subject?.ops.includes(c.op) ? subject.ops : [c.op, ...(subject?.ops ?? [])];
          // with an "or" in play, tests joined by "and" are marked as belonging together
          const grouped = bracketed && ((i > 0 && c.join === "and") || draft.conds[i + 1]?.join === "and");
          return (
            <div key={i} className={`builder__row builder__row--cond${grouped ? " builder__row--grouped" : ""}${i > 0 ? ` builder__row--${c.join}` : ""}`}>
              {i === 0 ? (
                <span />
              ) : (
                <select className="select builder__join" aria-label={t.joinLabel} value={c.join} onChange={(e) => setCond(i, { join: e.target.value as Join })}>
                  <option value="and">{t.joins.and}</option>
                  <option value="or">{t.joins.or}</option>
                </select>
              )}
              <select className="select" value={c.field} onChange={(e) => setCond(i, newCond(c.join, e.target.value))}>
                {!subject && <option value={c.field}>{t.subjects[c.field] ?? c.field}</option>}
                {SUBJECTS.map((k) => (
                  <option key={k.field} value={k.field}>
                    {t.subjects[k.field]}
                  </option>
                ))}
              </select>
              <select className="select" value={c.op} onChange={(e) => setCond(i, { op: e.target.value })}>
                {ops.map((op) => (
                  <option key={op} value={op}>
                    {t.verbs[`${c.field}.${op}`] ?? op.replace(/_/g, " ")}
                  </option>
                ))}
              </select>
              {input === "label" ? (
                <select className="select builder__value" value={c.text} onChange={(e) => setCond(i, { text: e.target.value })}>
                  <option value="" disabled />
                  {labels.map((l) => (
                    <option key={l.id} value={l.id}>
                      {l.name}
                    </option>
                  ))}
                </select>
              ) : input === "source" ? (
                <select className="select builder__value" value={c.text} onChange={(e) => setCond(i, { text: e.target.value })}>
                  {Object.entries(t.sources).map(([id, name]) => (
                    <option key={id} value={id}>
                      {name}
                    </option>
                  ))}
                </select>
              ) : input === "minutes" ? (
                <span className="builder__value builder__minutes">
                  <input className="input" type="number" min={1} value={c.text} onChange={(e) => setCond(i, { text: e.target.value })} />
                  {t.minutesSuffix}
                </span>
              ) : (
                <input
                  className="input builder__value"
                  value={c.text}
                  placeholder={input === "phrases" ? t.phrasesPlaceholder : t.tagPlaceholder}
                  title={input === "phrases" ? t.phrasesHint : undefined}
                  onChange={(e) => setCond(i, { text: e.target.value })}
                />
              )}
              <button type="button" className="btn btn--quiet btn--small" onClick={() => setDraft((d) => ({ ...d, conds: d.conds.filter((_, n) => n !== i) }))}>
                {t.remove}
              </button>
            </div>
          );
        })}
        <button type="button" className="btn btn--small builder__add" onClick={() => setDraft((d) => ({ ...d, conds: [...d.conds, newCond("and", "labels")] }))}>
          <PlusIcon />
          {t.addCond}
        </button>
        {draft.conds.some((c) => c.field === "labels") && <p className="builder__hint">{t.steps.runsOnce}</p>}
      </div>

      <div className="builder__part">
        <div className="builder__head">
          <span className="rule__word">{t.then}</span>
        </div>
        {draft.then.map((a, i) => {
          const input = ACT_KINDS.find((k) => k.action === a.action)?.input ?? "none";
          // what a label does and what a tag does, said where the choice between them is made
          const keeps = input === "above" && madeAbove(i).length > 0;
          const hint = a.action === "label.add" ? t.labelHint : a.action === "tag.add" ? t.tagHint : keeps ? (a.action === "title.set" ? t.steps.takesTitle : t.steps.addsReport) : null;
          return (
            <Fragment key={i}>
            <div className="builder__row builder__row--act">
              <span className="builder__number">{draft.then.length > 1 ? `${i + 1}.` : ""}</span>
              <button type="button" className="select builder__kind" aria-haspopup="dialog" aria-label={`${t.picker.change}: ${t.actKinds[a.action] ?? a.action}`} onClick={() => setPicking(i)}>
                {t.actKinds[a.action] ?? a.action}
              </button>
              {input === "label" ? (
                <>
                  <select className="select builder__value" value={a.value} onChange={(e) => setAct(i, { value: e.target.value })}>
                    <option value="" disabled />
                    {labels.map((l) => (
                      <option key={l.id} value={l.id}>
                        {l.name}
                      </option>
                    ))}
                    <option value={NEW_LABEL}>{t.newLabel}</option>
                  </select>
                  {a.value === NEW_LABEL && (
                    <input className="input builder__value" autoFocus value={a.fresh} placeholder={t.newLabelPlaceholder} onChange={(e) => setAct(i, { fresh: e.target.value })} />
                  )}
                </>
              ) : input === "script" ? (
                <select className="select builder__value" value={a.value} onChange={(e) => setAct(i, { value: e.target.value })}>
                  <option value="" disabled>
                    {scripts.length === 0 ? t.noScripts : ""}
                  </option>
                  {scripts.map((s) => (
                    <option key={s} value={s}>
                      {s}
                    </option>
                  ))}
                </select>
              ) : input === "text" ? (
                <input
                  className="input builder__value"
                  value={a.value}
                  placeholder={a.action === "note.append" ? t.notePlaceholder : t.tagPlaceholder}
                  onChange={(e) => setAct(i, { value: e.target.value })}
                />
              ) : input === "above" ? (
                (() => {
                  const above = madeAbove(i);
                  if (above.length === 0) return <span className="builder__value builder__fills">{t.needsReport}</span>;
                  const from = above.find((m) => m.name === takes(asRule.then[i])) ?? above[above.length - 1];
                  return (
                    <span className="builder__value builder__uses">
                      {above.length > 1 ? (
                        <>
                          {t.steps.uses}
                          <select className="select select--small" aria-label={t.steps.usesWhich} value={from.name} onChange={(e) => setAct(i, { args: use({ action: a.action, args: a.args }, e.target.value).args })}>
                            {above.map((m) => (
                              <option key={m.name} value={m.name}>
                                {m.shown}
                              </option>
                            ))}
                          </select>
                        </>
                      ) : (
                        <>
                          {t.steps.uses} <span className="chip chip--made">{from.shown}</span>
                        </>
                      )}
                    </span>
                  );
                })()
              ) : (
                <span className="builder__value">{made[i] && <MakesChip name={made[i].shown} />}</span>
              )}
              {draft.then.length > 1 && (
                <button type="button" className="btn btn--quiet btn--small" onClick={() => setDraft((d) => ({ ...d, then: d.then.filter((_, n) => n !== i) }))}>
                  {t.remove}
                </button>
              )}
            </div>
            {hint && <p className="builder__hint">{hint}</p>}
            {input === "prompt" && <PromptStep api={api} value={a.value} args={a.args} flags={a.flags} fields={a.fields} above={madeAbove(i)} who={ASKERS[a.action]} onChange={(patch) => setAct(i, patch)} />}
            </Fragment>
          );
        })}
        <button
          type="button"
          className="btn btn--small builder__add"
          aria-haspopup="dialog"
          onClick={() => setPicking("new")}
        >
          <PlusIcon />
          {t.addAct}
        </button>
      </div>

      {picking !== null && <ActionPicker current={picking === "new" ? undefined : draft.then[picking]?.action} hasResponse={madeAbove(picking === "new" ? draft.then.length : picking).length > 0} onClose={picked} />}

      <label className="builder__part builder__name">
        <span className="rule__word">{t.name}</span>
        <input className="input" value={draft.title} placeholder={t.namePlaceholder} title={t.nameHint} onChange={(e) => setDraft((d) => ({ ...d, title: e.target.value }))} />
      </label>

      <div className="builder__foot">
        <span className={`builder__says${error ? " builder__says--error" : ""}`} role={error ? "alert" : undefined}>
          {error ?? lacks ?? (rule ? "" : t.fromNowOn)}
        </span>
        <button type="button" className="btn btn--small" disabled={!rule} title={rule ? undefined : t.tryIt.saveFirst} aria-expanded={trying} onClick={() => setTrying((on) => !on)}>
          {t.tryIt.button}
        </button>
        {onDelete && (
          <button type="button" className="btn btn--quiet btn--danger btn--small" disabled={saving} onClick={onDelete}>
            {t.deleteRule}
          </button>
        )}
        <button type="button" className="btn btn--small" disabled={saving} onClick={onCancel}>
          {t.cancel}
        </button>
        <button type="submit" className="btn btn--primary btn--small" disabled={saving || lacks !== null}>
          {t.save}
        </button>
      </div>
      {trying && rule && <TryRule api={api} rule={rule.id} unsaved={JSON.stringify(draft) !== initial} />}
    </form>
  );
}

function Row({ rule, labels, busy, onToggle, onEdit }: { rule: RuleView; labels: LabelInfo[]; busy: boolean; onToggle: (on: boolean) => void; onEdit?: () => void }) {
  const t = strings.rules;
  const ran = !rule.on ? t.off : rule.ran_week === 0 ? t.notThisWeek : t.ranThisWeek(rule.ran_week);
  const from = rule.editable ? null : rule.file === "built in" ? t.builtIn : t.fromFile(rule.file);
  const simple = rule.simple;
  const brackets = simple !== null && needsBrackets(simple.groups);
  return (
    <li className={`rule${rule.on ? "" : " rule--off"}`}>
      <div className="rule__main">
        <div className="rule__says" title={rule.title || rule.id}>
          <span className="rule__word">{t.when}</span>
          <span className="rule__flow">
          {simple ? (
            simple.groups.length === 0 ? (
              <span className="rule__lead">{t.always}</span>
            ) : (
              simple.groups.map((g, n) => (
                <span key={n} className="rule__cond">
                  {n > 0 && <span className="rule__join">{t.or.trim()}</span>}
                  {brackets && g.length > 1 && <span className="rule__join">(</span>}
                  {g.map((c, i) => {
                    const said = sayCond(c, labels);
                    return (
                      <span key={i} className="rule__cond">
                        {i > 0 && <span className="rule__join">{t.and.trim()}</span>}
                        <span className="rule__lead">{said.lead}</span>
                        {said.chips.map((chip, k) => (
                          <span key={k} className="rule__chip" title={chip.label ? labels.find((l) => l.id === chip.label)?.description : undefined}>
                            {chip.label && <span className={`label-dot label-dot--${chip.label}`} aria-hidden="true" />}
                            {chip.text}
                          </span>
                        ))}
                      </span>
                    );
                  })}
                  {brackets && g.length > 1 && <span className="rule__join">)</span>}
                </span>
              ))
            )
          ) : (
            <>
              <span className="rule__lead">{rule.title || rule.id}</span>
              <code className="rule__chip rule__chip--code">{rule.cond || t.always}</code>
            </>
          )}
          <span className="rule__then">
            <span className="rule__word rule__word--then">{t.then}</span>
            <span className="rule__chip">
              {simple ? sayThen(simple.then, labels) : rule.then.map((a) => a.title ?? t.core[a.action] ?? a.action).join(t.and)}
            </span>
          </span>
          </span>
        </div>
        <div className="rule__note">{[ran, from].filter(Boolean).join(" · ")}</div>
      </div>
      {onEdit && (
        <button type="button" className="btn btn--quiet btn--small" onClick={onEdit}>
          {t.edit}
        </button>
      )}
      <input
        type="checkbox"
        className="switch"
        aria-label={t.switchLabel(rule.title || rule.id)}
        checked={rule.on}
        disabled={busy}
        onChange={(e) => onToggle(e.target.checked)}
      />
    </li>
  );
}

/** The rules Lake follows, each with a switch, a builder for new ones, and the plugins that give them things to do. */
export function Rules({ api, labels, onReveal, onError, onLabelsChanged, onOpen, onUndo }: Props) {
  const t = strings.rules;
  const [listing, setListing] = useState<RuleListing | null>(null);
  const [plugins, setPlugins] = useState<PluginList | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  // The rule in the builder: its id, "" for a new one, null when the builder is shut.
  const [editing, setEditing] = useState<string | null>(null);
  const [activity, setActivity] = useState<RuleActivity[] | null>(null);
  const [allRuns, setAllRuns] = useState(false);
  const loadRuns = useCallback(() => api.ruleActivity(null, RUNS_ASKED).then(setActivity).catch(onError), [api, onError]);
  useEffect(() => {
    api.listRules().then(setListing).catch(onError);
    api.listPlugins().then(setPlugins).catch(onError);
    void loadRuns();
  }, [api, onError, loadRuns]);
  const undo = useCallback(
    (memoryId: string, rule: string) => {
      void onUndo(memoryId, rule).then(() => {
        void loadRuns();
        api.listRules().then(setListing).catch(onError);
      });
    },
    [api, onUndo, onError, loadRuns],
  );
  const runCount = activity?.filter((a) => !a.undone).length ?? 0;
  const runDays = useMemo(() => {
    const days = runsByDay(activity ?? [], dayKey);
    if (allRuns) return days;
    // the latest few: whole days while they fit, then the part of a day that does
    const shown: typeof days = [];
    for (const d of days) {
      const room = RUNS_SHOWN - shown.reduce((n, x) => n + x.runs.length, 0);
      if (room <= 0) break;
      shown.push({ ...d, runs: d.runs.slice(0, room) });
    }
    return shown;
  }, [activity, allRuns]);
  const toggle = useCallback(
    (rule: string, on: boolean) => {
      setBusy(rule);
      api
        .setRuleOn(rule, on)
        .then(setListing)
        .catch(onError)
        .finally(() => setBusy(null));
    },
    [api, onError],
  );
  const save = useCallback(
    async (draft: Draft) => {
      // labels the rule asks for are made first, so the rule can name them
      const made = new Map<string, string>();
      for (const a of draft.then) {
        const name = a.fresh.trim();
        if (a.value === NEW_LABEL && !made.has(name)) made.set(name, (await api.addLabel(name)).id);
      }
      if (made.size > 0) onLabelsChanged();
      setListing(await api.saveRule(toRule(draft, made)));
      setEditing(null);
    },
    [api, onLabelsChanged],
  );
  const remove = useCallback(
    (rule: string) => {
      api
        .deleteRule(rule)
        .then((l) => {
          setListing(l);
          setEditing(null);
        })
        .catch(onError);
    },
    [api, onError],
  );
  const editor = (rule: SimpleRule | null) => (
    <Editor
      api={api}
      rule={rule}
      labels={labels}
      scripts={plugins?.scripts ?? []}
      onSave={save}
      onCancel={() => setEditing(null)}
      onDelete={rule ? () => remove(rule.id) : undefined}
    />
  );
  return (
    <article className="rules" aria-label={t.title}>
      <header className="rules__top">
        <p className="rules__intro">{t.intro}</p>
        <button type="button" className="btn btn--primary" disabled={editing !== null} onClick={() => setEditing("")}>
          {t.newRule}
        </button>
      </header>
      <section className="panel" aria-label={t.yours}>
        <div className="rules__head">
          <h2 className="panel__title">{t.yours}</h2>
          {listing && (
            <button type="button" className="btn btn--small" title={listing.folder} onClick={() => onReveal(listing.folder)}>
              {t.showFolder}
            </button>
          )}
        </div>
        <ul className="rules__list">
          {editing === "" && <li className="rule rule--editing">{editor(null)}</li>}
          {listing?.rules.map((r) =>
            editing === r.id && r.simple ? (
              <li key={r.id} className="rule rule--editing">
                {editor(r.simple)}
              </li>
            ) : (
              <Row
                key={r.id}
                rule={r}
                labels={labels}
                busy={busy === r.id}
                onToggle={(on) => toggle(r.id, on)}
                onEdit={r.editable && r.simple && editing === null ? () => setEditing(r.id) : undefined}
              />
            ),
          )}
        </ul>
      </section>
      {listing && listing.problems.length > 0 && (
        <section className="panel" aria-label={t.problems}>
          <h2 className="panel__title">{t.problems}</h2>
          <ul className="rules__list">
            {listing.problems.map((p, i) => (
              <li key={i} className="rule">
                <div className="rule__main">
                  <div className="rule__title">{[p.file, p.rule].filter(Boolean).join(" · ")}</div>
                  <div className="rule__note rule__note--text">{p.error ? t.leftOut(p.message) : p.message}</div>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
      {plugins && (
        <section className="panel" aria-label={t.plugins}>
          <div className="rules__head">
            <h2 className="panel__title">{t.plugins}</h2>
            <span className="rules__buttons">
              <button type="button" className="btn btn--small" title={plugins.scripts_folder} onClick={() => onReveal(plugins.scripts_folder)}>
                {t.showScripts}
              </button>
              <button type="button" className="btn btn--small" title={plugins.folder} onClick={() => onReveal(plugins.folder)}>
                {t.showFolder}
              </button>
            </span>
          </div>
          <ul className="rules__list">
            {plugins.plugins.map((p) => (
              <li key={p.name} className={`rule${p.problem ? " rule--off" : ""}`}>
                <div className="rule__main">
                  <div className="rule__title">{p.actions.map((a) => a.title).join(", ") || p.name}</div>
                  <div className="rule__note">
                    {p.problem ? t.notLoaded(p.problem) : p.dir ? t.fromFolder(p.name) : t.builtIn}
                    {" · "}
                    <code>{p.actions.map((a) => a.id).join(", ")}</code>
                  </div>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
      {activity && (
        <section className="panel" aria-label={t.runs}>
          <h2 className="panel__title">{t.runs}</h2>
          {runCount === 0 ? (
            <p className="runs__none">{t.runsNone}</p>
          ) : (
            <table className="runs">
              <thead>
                <tr>
                  <th scope="col">{t.runsWhen}</th>
                  <th scope="col">{t.runsRule}</th>
                  <th scope="col">{t.runsMemory}</th>
                  <th scope="col">{t.runsDid}</th>
                  <th scope="col" />
                </tr>
              </thead>
              {runDays.map((d) => (
                <tbody key={d.day}>
                  <tr className="runs__day">
                    <th scope="colgroup" colSpan={5}>{dayLabel(d.day)}</th>
                  </tr>
                  {d.runs.map((a, i) => (
                    <tr key={`${a.at}/${a.memory_id}/${a.rule}/${i}`} data-memory={a.memory_id ?? undefined}>
                      <td className="runs__when">{formatTime(a.at)}</td>
                      <td className="runs__rule">{a.rule_title || a.rule}</td>
                      <td className="runs__memory">
                        {a.memory_id ? (
                          <button type="button" className="runs__open ellipsis" title={a.memory_title} onClick={() => onOpen(a.memory_id!)}>
                            {a.memory_title || a.memory_id}
                          </button>
                        ) : (
                          <span className="faint">{t.runsNoMemory}</span>
                        )}
                      </td>
                      <td className="runs__did">
                        {a.did.map((x, n) => (
                          <div key={n} className={x.ok || x.state === "waiting" || x.state === "declined" || x.state === "queued" ? undefined : "ran__what--failed"}>
                            {x.state === "waiting" ? strings.steps.stateWaiting
                              : x.state === "declined" ? strings.steps.stateDeclined
                              : x.state === "queued" ? strings.steps.stateQueued
                              : x.ok ? x.note.charAt(0).toUpperCase() + x.note.slice(1)
                              : strings.today.couldNot(x.note)}
                            {x.values && x.values.length > 0 && (
                              <details className="runs__values">
                                <summary>{x.state === "done" ? strings.steps.sent : strings.steps.wouldSend}</summary>
                                <ValueTable values={x.values} />
                              </details>
                            )}
                          </div>
                        ))}
                      </td>
                      <td className="runs__undo">
                        {a.can_undo && a.memory_id && (
                          <button
                            type="button"
                            className="btn btn--quiet btn--small"
                            title={undoLeavesScript(a) ? strings.today.undoKeepsScript : undefined}
                            onClick={() => undo(a.memory_id!, a.rule)}
                          >
                            {strings.today.undo}
                          </button>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              ))}
            </table>
          )}
          {!allRuns && runCount > RUNS_SHOWN && (
            <div className="runs__more">
              <button type="button" className="btn btn--small" onClick={() => setAllRuns(true)}>
                {t.runsOlder(runCount - RUNS_SHOWN)}
              </button>
            </div>
          )}
        </section>
      )}
    </article>
  );
}
