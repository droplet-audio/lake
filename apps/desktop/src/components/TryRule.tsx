import { useEffect, useState } from "react";
import type { LakeApi, MemorySummary, TriedRule } from "../api/types";
import { errorMessage, formatTime } from "../lib/format";
import { madeNames } from "../lib/rules";
import { ValueTable } from "./StepCard";
import { strings } from "../strings";

interface Props {
  api: Pick<LakeApi, "listMemories" | "tryRule">;
  rule: string;
  /** The form has changes the saved rule does not: say that the saved one is tried. */
  unsaved: boolean;
}

/** How much of a result is shown before "…". */
const SHOWN = 700;

/**
 * Try a rule on a memory the person picks: what each step would make and what
 * a step that sends would send. Nothing is sent, asked or written.
 */
export function TryRule({ api, rule, unsaved }: Props) {
  const t = strings.rules.tryIt;
  const [memories, setMemories] = useState<MemorySummary[]>([]);
  const [picked, setPicked] = useState("");
  const [tried, setTried] = useState<{ on: string; result: TriedRule } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    api
      .listMemories(30)
      .then((list) => live && setMemories(list))
      .catch((e) => live && setError(errorMessage(e)));
    return () => {
      live = false;
    };
  }, [api]);
  const run = (id: string) => {
    setPicked(id);
    setError(null);
    if (!id) return;
    api
      .tryRule(id, rule)
      .then((result) => setTried({ on: id, result }))
      .catch((e) => setError(errorMessage(e)));
  };
  const shown = tried?.on === picked ? tried.result : null;
  return (
    <section className="try" aria-label={t.title}>
      <div className="try__head">
        <span className="rule__word">{t.title}</span>
        <select className="select" aria-label={t.pick} value={picked} onChange={(e) => run(e.target.value)}>
          <option value="">{t.pick}</option>
          {memories.map((m) => (
            <option key={m.id} value={m.id}>
              {m.title || t.untitled} · {formatTime(m.when)}
            </option>
          ))}
        </select>
        <span className="try__safe">{t.safe}</span>
      </div>
      {unsaved && <p className="builder__hint try__note">{t.unsaved}</p>}
      {error && (
        <p className="builder__hint builder__hint--error" role="alert">
          {error}
        </p>
      )}
      {shown && !shown.holds && <p className="builder__hint try__note">{t.wouldNotRun}</p>}
      {shown && (
        <ol className="try__steps">
          {shown.steps.map((s, i, steps) => {
            const names = madeNames(steps);
            const text = s.made?.kind === "document" ? s.made.body : "";
            return (
              <li key={i} className={`try__step${s.ok ? "" : " try__step--failed"}`}>
                <div className="try__what">
                  <strong>{strings.rules.actKinds[s.action] ?? s.action}</strong>
                  <span>{s.ok ? s.note : t.fails(s.note)}</span>
                </div>
                {s.made?.kind === "document" && (
                  <div className="try__made">
                    <div className="try__from">{s.reused ? t.reused(names[i], formatTime(s.reused)) : t.notYet(names[i])}</div>
                    {s.reused && (
                      <>
                        {s.made.title && <div className="try__title">{s.made.title}</div>}
                        <p className="try__text">{text.length > SHOWN ? `${text.slice(0, SHOWN)}…` : text}</p>
                      </>
                    )}
                  </div>
                )}
                {(s.values?.length ?? 0) > 0 && (
                  <div className="try__made">
                    <div className="try__from">{t.wouldSend}</div>
                    <ValueTable values={(s.values ?? []).map((v) => ({ ...v, value: typeof v.value === "string" && v.value.length > SHOWN ? `${v.value.slice(0, SHOWN)}…` : v.value }))} />
                  </div>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}
