import { useEffect, useRef, useState } from "react";
import type { ConnectionChoice, LakeApi, SavedPrompt, SimpleField } from "../api/types";
import { errorMessage } from "../lib/format";
import { MEMORY_CHIPS, fieldHow, type FieldHow } from "../lib/rules";
import { PromptEditor } from "./PromptEditor";
import { strings } from "../strings";

/** A step of the builder that a connection does: what it needs beyond the one row. */
export interface StepProps {
  api: Pick<LakeApi, "connectionChoices" | "listPrompts" | "savePrompt" | "removePrompt">;
  /** The step's main value: the prompt, or the database. */
  value: string;
  args: Record<string, string>;
  flags: Record<string, boolean>;
  fields: Record<string, SimpleField>;
  /** What the steps above make, by the names later steps use. */
  above: string[];
  /** The model this step asks, or the one that fills its fields. */
  who: string;
  onChange: (patch: { value?: string; args?: Record<string, string>; flags?: Record<string, boolean>; fields?: Record<string, SimpleField> }) => void;
}

const shown = (name: string) => name.charAt(0).toUpperCase() + name.slice(1);

/** "Makes Report": what a step hands to the ones below. */
export function MakesChip({ name }: { name: string }) {
  return (
    <span className="builder__makes">
      {strings.rules.steps.makes} <span className="chip chip--made">{shown(name)}</span>
    </span>
  );
}

/** Ask Claude or ChatGPT: the prompt the person writes, with a menu that drops in what Claude should read. */
export function PromptStep({ api, value, flags, above, who, onChange }: StepProps) {
  const t = strings.rules.steps;
  const box = useRef<HTMLTextAreaElement>(null);
  const [mine, setMine] = useState<SavedPrompt[]>([]);
  // the name being typed for "Save to my prompts"; null when not saving
  const [naming, setNaming] = useState<string | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    // the editor may have saved or removed prompts: read them again when it shuts
    if (editing) return;
    let live = true;
    api
      .listPrompts()
      .then((list) => live && setMine(list))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [api, editing]);
  const keep = () => {
    const name = (naming ?? "").trim();
    api
      .savePrompt(name, value)
      .then((list) => {
        setMine(list);
        setNaming(null);
        setSaid(t.savedAs(name));
      })
      .catch((e) => setSaid(errorMessage(e)));
  };
  const insert = (chip: string) => {
    const at = box.current?.selectionStart ?? value.length;
    onChange({ value: `${value.slice(0, at)}${chip}${value.slice(at)}` });
    box.current?.focus();
  };
  return (
    <div className="builder__step">
      <textarea
        ref={box}
        className="input builder__prompt"
        aria-label={t.prompt(who)}
        rows={5}
        value={value}
        placeholder={t.promptPlaceholder}
        onChange={(e) => onChange({ value: e.target.value })}
      />
      {editing && (
        <PromptEditor
          api={api}
          value={value}
          above={above}
          who={who}
          onClose={(text) => {
            setEditing(false);
            if (text !== null) onChange({ value: text });
          }}
        />
      )}
      <div className="builder__step-foot">
        <button type="button" className="btn btn--small" onClick={() => setEditing(true)}>
          {t.openEditor}
        </button>
        <select className="select select--small" aria-label={t.insert} value="" onChange={(e) => e.target.value && insert(e.target.value)}>
          <option value="">{t.insert}</option>
          {MEMORY_CHIPS.map((c) => (
            <option key={c.chip} value={c.chip}>
              {t.chips[c.name]}
            </option>
          ))}
          {above.map((name) => (
            <option key={name} value={`{{ ${name} }}`}>
              {shown(name)}
            </option>
          ))}
        </select>
        <select
          className="select select--small"
          aria-label={t.myPrompts}
          value=""
          disabled={mine.length === 0}
          onChange={(e) => {
            // a copy: changing the saved prompt later changes no rule
            const picked = mine.find((p) => p.name === e.target.value);
            if (picked) onChange({ value: picked.text });
          }}
        >
          <option value="">{mine.length === 0 ? t.noPrompts : t.myPrompts}</option>
          {mine.map((p) => (
            <option key={p.name} value={p.name}>
              {p.name}
            </option>
          ))}
        </select>
        {naming === null ? (
          <button type="button" className="btn btn--quiet btn--small" disabled={!value.trim()} onClick={() => setNaming("")}>
            {t.savePrompt}
          </button>
        ) : (
          <>
            <input className="input builder__prompt-name" autoFocus aria-label={t.promptName} placeholder={t.promptName} value={naming} onChange={(e) => setNaming(e.target.value)} />
            <button type="button" className="btn btn--small" disabled={!naming.trim()} onClick={keep}>
              {t.save}
            </button>
          </>
        )}
        <label className="builder__tick">
          <input type="checkbox" checked={flags.search === true} onChange={(e) => onChange({ flags: { ...flags, search: e.target.checked } })} />
          {t.search(who)}
        </label>
      </div>
      {said && <p className="builder__fills">{said}</p>}
    </div>
  );
}

/** Make a Notion page: the database, and for each of its fields who fills it. */
export function NotionStep({ api, value, args, flags, fields, above, who, onChange }: StepProps) {
  const t = strings.rules.steps;
  const [databases, setDatabases] = useState<ConnectionChoice[] | null>(null);
  const [loaded, setLoaded] = useState<{ database: string; list: ConnectionChoice[] } | null>(null);
  const columns = loaded?.database === value ? loaded.list : null;
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    let live = true;
    api
      .connectionChoices("notion", "database", null)
      .then((list) => live && setDatabases(list))
      .catch((e) => live && setError(t.notSetUp(errorMessage(e))));
    return () => {
      live = false;
    };
  }, [api, t]);
  useEffect(() => {
    if (!value) return;
    let live = true;
    api
      .connectionChoices("notion", `fields:${value}`, null)
      .then((list) => live && setLoaded({ database: value, list }))
      .catch((e) => live && setError(errorMessage(e)));
    return () => {
      live = false;
    };
  }, [api, value]);

  const source = above.length > 0 ? shown(above[above.length - 1]) : t.whatWasSaid;
  const byClaude = (columns ?? []).filter((c) => fieldHow(fields[c.value]) === "claude").map((c) => c.label);
  const fixed = (columns ?? []).filter((c) => fields[c.value]?.always !== undefined);
  const setField = (c: ConnectionChoice, how: FieldHow, text = "") => {
    const next = { ...fields };
    if (how === "claude") delete next[c.value];
    else if (how === "empty") next[c.value] = { name: c.label, empty: true };
    else next[c.value] = { name: c.label, always: how === "memory" ? text || MEMORY_CHIPS[0].chip : text };
    onChange({ fields: next });
  };
  return (
    <div className="builder__step">
      <div className="builder__step-row">
        <select className="select" aria-label={t.database} value={value} onChange={(e) => onChange({ value: e.target.value, fields: {} })}>
          <option value="" disabled>
            {databases === null ? (error ? "" : t.loading) : databases.length === 0 ? t.noDatabases : t.chooseDatabase}
          </option>
          {value && !databases?.some((d) => d.value === value) && <option value={value}>{value}</option>}
          {databases?.map((d) => (
            <option key={d.value} value={d.value}>
              {d.label}
            </option>
          ))}
        </select>
      </div>
      {error && <p className="builder__hint builder__hint--error">{error}</p>}
      {value && columns && (
        <>
          <p className="builder__fills">
            {byClaude.length > 0 ? t.fills(who, byClaude.join(", "), source) : t.fillsNothing(who)}
            {fixed.map((c) => ` · ${t.always(c.label, fields[c.value].always ?? "")}`).join("")}{" "}
            <button type="button" className="btn btn--quiet btn--small" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
              {open ? t.done : t.change}
            </button>
          </p>
          {open && (
            <div className="builder__fields">
              {columns.map((c) => {
                const how = fieldHow(fields[c.value]);
                return (
                  <div key={c.value} className="builder__field">
                    <span>{c.label}</span>
                    <select className="select select--small" aria-label={c.label} value={how} onChange={(e) => setField(c, e.target.value as FieldHow)}>
                      <option value="claude">{t.howModel(who)}</option>
                      <option value="always">{t.how.always}</option>
                      <option value="memory">{t.how.memory}</option>
                      <option value="empty">{t.how.empty}</option>
                    </select>
                    {how === "always" && (
                      <input className="input" aria-label={t.valueOf(c.label)} value={fields[c.value]?.always ?? ""} onChange={(e) => setField(c, "always", e.target.value)} />
                    )}
                    {how === "memory" && (
                      <select className="select select--small" aria-label={t.valueOf(c.label)} value={fields[c.value]?.always} onChange={(e) => setField(c, "memory", e.target.value)}>
                        {MEMORY_CHIPS.filter((m) => m.field).map((m) => (
                          <option key={m.chip} value={m.chip}>
                            {t.chips[m.name]}
                          </option>
                        ))}
                      </select>
                    )}
                  </div>
                );
              })}
              <label className="builder__field builder__field--hint">
                <span>{t.hint}</span>
                <input className="input" value={args.fill_hint ?? ""} placeholder={t.hintPlaceholder} onChange={(e) => onChange({ args: { ...args, fill_hint: e.target.value } })} />
              </label>
            </div>
          )}
        </>
      )}
      <label className="builder__tick">
        <input type="checkbox" checked={flags.ask_first !== false} onChange={(e) => onChange({ flags: { ...flags, ask_first: e.target.checked } })} />
        {t.askFirst}
      </label>
    </div>
  );
}
