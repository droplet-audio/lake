import { useEffect, useState } from "react";
import type { StepAnswer, StepValue } from "../api/types";
import { errorMessage } from "../lib/format";
import { byModel } from "../lib/rules";
import { showValue, stopAskingByDefault, typedValue, type Ask } from "../lib/today";
import { strings } from "../strings";
import { CheckIcon, LinkIcon, RefreshIcon, SendIcon } from "./Icons";

/** What a card needs from the host to show and answer a step that asks. */
export interface StepActions {
  values: (memoryId: string, rule: string) => Promise<StepValue[]>;
  setValue: (memoryId: string, rule: string, name: string, value: unknown) => Promise<StepValue[]>;
  answer: (memoryId: string, rule: string, answer: StepAnswer, opts?: { step?: number; stopAsking?: boolean }) => Promise<void>;
  /** Go to where connections are set up. */
  openConnections?: () => void;
}

/** The exact values a step sends: one row each, the ones Claude filled marked, the sentence a value came from under it. */
export function ValueTable({ values, editing, onChange }: { values: StepValue[]; editing?: boolean; onChange?: (name: string, text: string, was: unknown) => void }) {
  const t = strings.steps;
  return (
    <table className="values">
      <tbody>
        {values.map((v) => (
          <tr key={v.name}>
            <th scope="row">{v.name}</th>
            <td>
              {editing ? (
                <input
                  className="input values__input"
                  aria-label={v.name}
                  defaultValue={showValue(v.value)}
                  onBlur={(e) => e.target.value !== showValue(v.value) && onChange?.(v.name, e.target.value, v.value)}
                />
              ) : (
                <span className={showValue(v.value) === "" ? "faint" : undefined}>
                  {showValue(v.value) === "" ? (v.note ? t.emptyBecause(v.note) : t.empty) : showValue(v.value)}
                  {byModel(v.by) && <span className="values__ai" title={t.filledBy(byModel(v.by)!)} aria-label={t.filledBy(byModel(v.by)!)}> ✦</span>}
                </span>
              )}
              {v.source && !editing && <div className="values__source">{t.source(v.source)}</div>}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/**
 * A step of a rule that stopped for the person, in Needs you. Waiting for a
 * yes: the values it would send, Send, Edit, Don't send and "Don't ask again
 * for this step". Failed: Retry from that step. Maybe done when Lake
 * stopped: Retry or Mark as done.
 */
export function StepCard({ memoryId, text, ask, steps, onOpen, onDismiss }: { memoryId: string; text: string; ask: Ask; steps: StepActions; onOpen: () => void; onDismiss: () => void }) {
  const t = strings.steps;
  const [values, setValues] = useState<StepValue[] | null>(null);
  const [editing, setEditing] = useState(false);
  const [stopAsking, setStopAsking] = useState(() => stopAskingByDefault(ask));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (ask.kind !== "approve") return;
    let live = true;
    steps
      .values(memoryId, ask.rule)
      .then((v) => live && setValues(v))
      .catch((e) => live && setError(errorMessage(e)));
    return () => {
      live = false;
    };
  }, [steps, memoryId, ask.kind, ask.rule, ask.step]);

  const answer = (a: StepAnswer, opts?: { step?: number; stopAsking?: boolean }) => {
    setBusy(true);
    setError(null);
    steps
      .answer(memoryId, ask.rule, a, opts)
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setBusy(false));
  };
  const change = (name: string, typed: string, was: unknown) =>
    void steps
      .setValue(memoryId, ask.rule, name, typedValue(typed, was))
      .then(setValues)
      .catch((e) => setError(errorMessage(e)));

  return (
    <>
      <div className="need__text">{text}</div>
      {ask.kind === "approve" && values && <ValueTable values={values} editing={editing} onChange={change} />}
      {ask.kind === "approve" && values?.some((v) => byModel(v.by)) && <div className="need__from">{t.legend(byModel(values.find((v) => byModel(v.by))?.by) ?? "")}</div>}
      {error && <div className="need__from ran__what--failed">{error}</div>}
      {ask.kind === "approve" && (
        <label className="need__check">
          <input type="checkbox" checked={stopAsking} onChange={(e) => setStopAsking(e.target.checked)} />
          {t.stopAsking}
        </label>
      )}
      <div className="need__actions">
        {ask.kind === "approve" && (
          <>
            <button type="button" className="btn btn--primary btn--small" disabled={busy || values === null} onClick={() => answer("send", { stopAsking })}>
              <SendIcon />
              {t.send}
            </button>
            <button type="button" className="btn btn--quiet btn--small" disabled={busy || values === null} onClick={() => setEditing((e) => !e)}>
              {editing ? t.editDone : t.edit}
            </button>
            <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={() => answer("dont_send")}>
              {t.dontSend}
            </button>
          </>
        )}
        {(ask.kind === "setup" || ask.kind === "cap") && steps.openConnections && (
          <button type="button" className="btn btn--primary btn--small" onClick={steps.openConnections}>
            <LinkIcon />
            {t.openConnections}
          </button>
        )}
        {(ask.kind === "setup" || ask.kind === "cap") && (
          <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={() => answer("retry", { step: ask.step })}>
            <RefreshIcon />
            {t.retryFrom(ask.step)}
          </button>
        )}
        {(ask.kind === "failed" || ask.kind === "unknown") && (
          <button type="button" className="btn btn--primary btn--small" disabled={busy} onClick={() => answer("retry", { step: ask.step })}>
            <RefreshIcon />
            {t.retryFrom(ask.step)}
          </button>
        )}
        {ask.kind === "unknown" && (
          <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={() => answer("done")}>
            <CheckIcon />
            {t.markDone}
          </button>
        )}
        {ask.kind === "edited" && (
          <button type="button" className="btn btn--primary btn--small" onClick={onDismiss}>
            <CheckIcon />
            {strings.today.done}
          </button>
        )}
        <button type="button" className="btn btn--quiet btn--small" onClick={onOpen}>
          {strings.today.open}
        </button>
      </div>
    </>
  );
}
