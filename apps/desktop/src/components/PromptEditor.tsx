import { useEffect, useRef, useState } from "react";
import type { LakeApi, SavedPrompt } from "../api/types";
import { errorMessage } from "../lib/format";
import { insert, lead, wrap, type Edit } from "../lib/prompt";
import { MEMORY_CHIPS } from "../lib/rules";
import { strings } from "../strings";
import { CheckIcon } from "./Icons";

interface Props {
  api: Pick<LakeApi, "listPrompts" | "savePrompt" | "removePrompt">;
  /** The prompt as the step has it. */
  value: string;
  /** The model the prompt is for. */
  who: string;
  /** What the steps above make: the name a prompt uses, and how it reads. */
  above: { name: string; shown: string }[];
  /** Done: the text the step takes, or null to leave it as it was. */
  onClose: (text: string | null) => void;
}

/**
 * Room to write a prompt: a large box, Markdown formatting, what the prompt
 * can read from the memory, and the person's saved prompts to load, name
 * and keep. A saved prompt is copied in; changing it later changes no rule.
 */
export function PromptEditor({ api, value, above, who, onClose }: Props) {
  const t = strings.rules.editor;
  const dialog = useRef<HTMLDialogElement>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState(value);
  const [mine, setMine] = useState<SavedPrompt[]>([]);
  const [name, setName] = useState("");
  const [said, setSaid] = useState<string | null>(null);
  // where the caret goes once the changed text is on screen
  const caret = useRef<[number, number] | null>(null);

  useEffect(() => {
    const d = dialog.current;
    if (d && !d.open) d.showModal();
  }, []);
  useEffect(() => {
    let live = true;
    api
      .listPrompts()
      .then((list) => live && setMine(list))
      .catch((e) => live && setSaid(errorMessage(e)));
    return () => {
      live = false;
    };
  }, [api]);
  useEffect(() => {
    if (caret.current && box.current) {
      box.current.focus();
      box.current.setSelectionRange(...caret.current);
      caret.current = null;
    }
  }, [text]);

  const change = (how: (edit: Edit) => Edit) => {
    const at = box.current;
    const next = how({ text, start: at?.selectionStart ?? text.length, end: at?.selectionEnd ?? text.length });
    caret.current = [next.start, next.end];
    setText(next.text);
  };
  const keep = () => {
    api
      .savePrompt(name.trim(), text)
      .then((list) => {
        setMine(list);
        setSaid(t.saved(name.trim()));
      })
      .catch((e) => setSaid(errorMessage(e)));
  };
  const drop = (which: string) => {
    api
      .removePrompt(which)
      .then(setMine)
      .catch((e) => setSaid(errorMessage(e)));
  };
  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  return (
    <dialog ref={dialog} className="prompt-editor" aria-labelledby="prompt-editor-title" onClose={() => onClose(null)}>
      <h2 id="prompt-editor-title" className="setup__title">
        {t.title}
      </h2>
      <div className="prompt-editor__cols">
        <aside className="prompt-editor__mine" aria-label={t.mine}>
          <div className="rule__word">{t.mine}</div>
          {mine.length === 0 && <p className="faint">{t.none}</p>}
          {mine.map((p) => (
            <div key={p.name} className="prompt-editor__saved">
              <button
                type="button"
                className="btn btn--quiet btn--small prompt-editor__load"
                title={t.loadHint}
                onClick={() => {
                  setText(p.text);
                  setName(p.name);
                  setSaid(t.loaded(p.name));
                }}
              >
                {p.name}
              </button>
              <button type="button" className="btn btn--quiet btn--small" aria-label={t.remove(p.name)} title={t.remove(p.name)} onClick={() => drop(p.name)}>
                ×
              </button>
            </div>
          ))}
        </aside>
        <div className="prompt-editor__main">
          <div className="prompt-editor__bar" role="toolbar" aria-label={t.formatting}>
            <button type="button" className="btn btn--small" title={t.bold} onClick={() => change((e) => wrap(e, "**"))}>
              <strong>B</strong>
            </button>
            <button type="button" className="btn btn--small" title={t.italic} onClick={() => change((e) => wrap(e, "*"))}>
              <em>I</em>
            </button>
            <button type="button" className="btn btn--small" title={t.heading} onClick={() => change((e) => lead(e, "## "))}>
              H
            </button>
            <button type="button" className="btn btn--small" title={t.list} onClick={() => change((e) => lead(e, "- "))}>
              {t.listShort}
            </button>
            <span className="prompt-editor__gap" />
            <span className="faint">{t.insert}</span>
            {MEMORY_CHIPS.map((c) => (
              <button key={c.chip} type="button" className="btn btn--small chip--made" onClick={() => change((e) => insert(e, c.chip))}>
                {strings.rules.steps.chips[c.name]}
              </button>
            ))}
            {above.map((made) => (
              <button key={made.name} type="button" className="btn btn--small chip--made" onClick={() => change((e) => insert(e, `{{ ${made.name} }}`))}>
                {made.shown}
              </button>
            ))}
          </div>
          <textarea ref={box} className="input prompt-editor__box" aria-label={strings.rules.steps.prompt(who)} value={text} placeholder={strings.rules.steps.promptPlaceholder} onChange={(e) => setText(e.target.value)} />
          <div className="prompt-editor__keep">
            <input className="input" aria-label={t.name} placeholder={t.name} value={name} onChange={(e) => setName(e.target.value)} />
            <button type="button" className="btn btn--small" disabled={!name.trim() || !text.trim()} onClick={keep}>
              {mine.some((p) => p.name === name.trim()) ? t.saveOver : t.save}
            </button>
            <span className="faint prompt-editor__count">{t.words(words)}</span>
          </div>
          {said && <p className="builder__fills">{said}</p>}
        </div>
      </div>
      <div className="prompt-editor__foot">
        <button type="button" className="btn btn--small" onClick={() => onClose(null)}>
          {t.cancel}
        </button>
        <button type="button" className="btn btn--primary btn--small" onClick={() => onClose(text)}>
          <CheckIcon />
          {t.use}
        </button>
      </div>
    </dialog>
  );
}
