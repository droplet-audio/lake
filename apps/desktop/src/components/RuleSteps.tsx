import { useEffect, useRef, useState } from "react";
import type { LakeApi, SavedPrompt, SimpleField } from "../api/types";
import { errorMessage } from "../lib/format";
import { MEMORY_CHIPS } from "../lib/rules";
import { PromptEditor } from "./PromptEditor";
import { strings } from "../strings";
import { CheckIcon, PencilIcon } from "./Icons";

/** A step of the builder that a connection does: what it needs beyond the one row. */
export interface StepProps {
  api: Pick<LakeApi, "connectionChoices" | "listPrompts" | "savePrompt" | "removePrompt">;
  /** The step's main value: the prompt, or the database. */
  value: string;
  args: Record<string, string>;
  flags: Record<string, boolean>;
  fields: Record<string, SimpleField>;
  /** What the steps above make: the name later steps use, and how it reads. */
  above: Made[];
  /** The model this step asks, or the one that fills its fields. */
  who: string;
  onChange: (patch: { value?: string; args?: Record<string, string>; flags?: Record<string, boolean>; fields?: Record<string, SimpleField> }) => void;
}

export interface Made {
  name: string;
  shown: string;
}

/** "Makes Claude response": what a step hands to the ones below. */
export function MakesChip({ name }: { name: string }) {
  return (
    <span className="builder__makes">
      {strings.rules.steps.makes} <span className="chip chip--made">{name}</span>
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
          <PencilIcon />
          {t.openEditor}
        </button>
        <select className="select select--small" aria-label={t.insert} value="" onChange={(e) => e.target.value && insert(e.target.value)}>
          <option value="">{t.insert}</option>
          {MEMORY_CHIPS.map((c) => (
            <option key={c.chip} value={c.chip}>
              {t.chips[c.name]}
            </option>
          ))}
          {above.map((made) => (
            <option key={made.name} value={`{{ ${made.name} }}`}>
              {made.shown}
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
              <CheckIcon />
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
