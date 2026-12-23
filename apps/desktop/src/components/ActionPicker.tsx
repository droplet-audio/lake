import { useEffect, useRef } from "react";
import { ACT_GROUPS, ASKERS } from "../lib/rules";
import { strings } from "../strings";

interface Props {
  /** The action the step has now; none for a step being added. */
  current?: string;
  /** True when a step above makes a response a "Use a response" action could take. */
  hasResponse: boolean;
  /** The action picked, or null when the person shut the picker. */
  onClose: (action: string | null) => void;
}

/** The builder's actions as a list to pick from: what each is called, and what it does. */
export function ActionPicker({ current, hasResponse, onClose }: Props) {
  const t = strings.rules.picker;
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = dialog.current;
    if (d && !d.open) d.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="picker"
      aria-labelledby="picker-title"
      onClose={() => onClose(null)}
      // a click on the dimmed page behind shuts it
      onClick={(e) => e.target === dialog.current && onClose(null)}
    >
      <div className="picker__head">
        <h2 id="picker-title" className="setup__title">
          {t.title}
        </h2>
        <button type="button" className="btn btn--quiet btn--small" onClick={() => onClose(null)}>
          {t.close}
        </button>
      </div>
      {ACT_GROUPS.map((g) => (
        <section key={g.group} className="picker__group" aria-label={t.groups[g.group]}>
          <div className="rule__word">{t.groups[g.group]}</div>
          {g.actions.map((action) => (
            <button key={action} type="button" className={`picker__row${action === current ? " picker__row--current" : ""}`} aria-current={action === current} onClick={() => onClose(action)}>
              <span className="picker__what">
                <span className="picker__name">{strings.rules.actKinds[action]}</span>
                <span className="picker__does">{t.does[action]}</span>
              </span>
              {action in ASKERS && (
                <span className="builder__makes">
                  {strings.rules.steps.makes} <span className="chip chip--made">{strings.rules.steps.response(ASKERS[action], 1)}</span>
                </span>
              )}
              {g.group === "use" && !hasResponse && <span className="picker__note">{t.needsAsk}</span>}
            </button>
          ))}
        </section>
      ))}
    </dialog>
  );
}
