import type { LabelInfo, MemorySummary, RuleActivity } from "../api/types";
import { formatDuration, formatTime, listJoin } from "../lib/format";
import { didLine } from "../lib/runs";
import { groupByLabel, undoLeavesScript, type Completed, type Need } from "../lib/today";
import { strings } from "../strings";
import { CheckIcon, RefreshIcon, UndoIcon } from "./Icons";
import { StepCard, type StepActions } from "./StepCard";
import { AddedMarks } from "./MemoryList";

interface Props {
  /** Local "YYYY-MM-DD" of the day on show. */
  day: string;
  /** That day's memories, newest first. */
  memories: MemorySummary[];
  labels: LabelInfo[];
  needs: Need[];
  /** False until every memory of the day was read for its to-dos. */
  needsReady: boolean;
  /** The day's to-dos that are ticked off, the latest first. */
  completed: Completed[];
  /** Rule titles by id, for "Rule: …" under what a rule put in Needs you. */
  ruleTitles: ReadonlyMap<string, string>;
  onOpen: (id: string) => void;
  onDone: (memoryId: string, text: string) => void;
  onResume: (id: string) => void;
  /** How a card shows and answers a step of a rule that asks. */
  steps: StepActions;
}

function longDate(day: string): string {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d).toLocaleDateString(undefined, { day: "numeric", month: "long", year: "numeric" });
}

/** "1 hour 37 minutes", "12 minutes", "under a minute". */
function spokenDuration(ms: number): string {
  const t = strings.today;
  const minutes = Math.round(ms / 60_000);
  if (minutes < 1) return t.underAMinute;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return [h > 0 ? t.hours(h) : null, m > 0 ? t.minutes(m) : null].filter(Boolean).join(" ");
}

function NeedCard({ need, memory, ruleTitles, steps, onOpen, onDone, onResume }: { need: Need; memory: MemorySummary } & Pick<Props, "ruleTitles" | "steps" | "onOpen" | "onDone" | "onResume">) {
  const t = strings.today;
  const from = t.from(memory.title, formatTime(memory.when));
  if (need.kind === "action" && need.ask) {
    const s = strings.steps;
    const kind = need.ask.kind === "approve" ? s.kindApprove : need.ask.kind === "failed" ? s.kindStopped : s.kindCheck;
    return (
      <li className={`need need--step need--${need.ask.kind}`} data-memory={memory.id}>
        <div className="need__kind">
          <span className="need__dot" aria-hidden="true" />
          {kind}
        </div>
        <StepCard memoryId={memory.id} text={need.text} ask={need.ask} steps={steps} onOpen={() => onOpen(memory.id)} onDismiss={() => onDone(memory.id, need.text)} />
        <div className="need__from ellipsis" title={from}>{from}</div>
      </li>
    );
  }
  const kind = need.kind === "failed" ? t.kindFailed : t.kindAction;
  const text = need.kind === "failed" ? memory.title : need.text;
  const rule = need.kind === "action" && need.rule ? t.byRule(ruleTitles.get(need.rule) || need.rule) : null;
  return (
    <li className={`need need--${need.kind}`} data-memory={memory.id}>
      <div className="need__kind">
        <span className="need__dot" aria-hidden="true" />
        {kind}
      </div>
      <div className="need__text">{text}</div>
      <div className="need__from ellipsis" title={from}>
        {need.kind === "failed" ? formatTime(memory.when) : from}
      </div>
      {rule && <div className="need__from ellipsis" title={rule}>{rule}</div>}
      <div className="need__actions">
        {need.kind === "failed" ? (
          <button type="button" className="btn btn--primary btn--small" onClick={() => onResume(memory.id)}>
            <RefreshIcon />
            {strings.detail.failedRetry}
          </button>
        ) : (
          <button type="button" className="btn btn--primary btn--small" onClick={() => onDone(memory.id, need.text)}>
            <CheckIcon />
            {t.done}
          </button>
        )}
        <button type="button" className="btn btn--quiet btn--small" onClick={() => onOpen(memory.id)}>
          {t.open}
        </button>
      </div>
    </li>
  );
}

function Card({ memory, onOpen }: { memory: MemorySummary; onOpen: (id: string) => void }) {
  const pending = memory.status === "transcribing" || memory.status === "labelling";
  const body =
    memory.status === "failed" ? strings.list.failed
    : pending ? (memory.status === "labelling" ? strings.list.labelling : strings.list.transcribing)
    : memory.summary;
  const meta = [formatTime(memory.when), formatDuration(memory.duration_ms), listJoin(memory.people)].filter(Boolean).join(" · ");
  return (
    <li>
      <button type="button" className="daycard" data-memory={memory.id} onClick={() => onOpen(memory.id)}>
        <span className="daycard__title">{memory.title}</span>
        {body && <span className={`daycard__body${pending ? " faint" : ""}`}>{body}</span>}
        <span className="daycard__meta">
          {meta}
          <AddedMarks by={memory.added_by} className="daycard__by" />
        </span>
      </button>
    </li>
  );
}

/** One time a rule acted: what it did, which rule, and a way to take it back. */
export function RanItem({ ran, onUndo }: { ran: RuleActivity; onUndo: (memoryId: string, rule: string) => void }) {
  const t = strings.today;
  return (
    <li className="ran" data-memory={ran.memory_id ?? undefined}>
      <div className="ran__main">
        {ran.did.map((d, i) => {
          const line = didLine(d);
          return (
            <div key={i} className={`ran__what${line.failed ? " ran__what--failed" : ""}`}>
              {line.text}
            </div>
          );
        })}
        <div className="ran__rule ellipsis">{t.byRule(ran.rule_title || ran.rule)}</div>
        {ran.can_undo && undoLeavesScript(ran) && <div className="ran__rule">{t.undoKeepsScript}</div>}
      </div>
      {ran.can_undo && ran.memory_id && (
        <button
          type="button"
          className="btn btn--quiet btn--small"
          title={undoLeavesScript(ran) ? t.undoKeepsScript : undefined}
          onClick={() => onUndo(ran.memory_id!, ran.rule)}
        >
          <UndoIcon />
          {t.undo}
        </button>
      )}
    </li>
  );
}

/**
 * The newest day at a glance: the few things that still want an answer on the
 * left with the ones already dealt with as thin rows under them, and every
 * memory of the day as a card, sorted by label, on the right.
 */
export function Today({ day, memories, labels, needs, needsReady, completed, ruleTitles, steps, onOpen, onDone, onResume }: Props) {
  const t = strings.today;
  const byId = new Map(memories.map((m) => [m.id, m]));
  // A label a rule or the person gave says more than the one Lake sorted it under, so it groups first.
  const groups = groupByLabel(memories, [...labels.filter((l) => l.color > 0), ...labels.filter((l) => l.color === 0)].map((l) => l.id));
  const names = new Map(labels.map((l) => [l.id, l.name]));
  const dealtWith = completed.filter((c) => byId.has(c.memoryId));
  const total = memories.reduce((sum, m) => sum + m.duration_ms, 0);
  const fromDroplet = memories.filter((m) => m.source_kind === "droplet").length;
  return (
    <article className="today" aria-label={strings.rail.today}>
      <header className="today__header">
        <p className="today__sub">
          {t.summary(memories.length, spokenDuration(total), longDate(day))}
          {fromDroplet > 0 && ` ${t.fromDroplet(fromDroplet)}`}
        </p>
      </header>
      <div className="today__body">
        <section className="today__needs" aria-label={t.needsYou}>
          <h2 className="section__heading">
            {t.needsYou}
            {needs.length > 0 && <span className="section__count">{needs.length}</span>}
          </h2>
          {needs.length === 0 ? (
            <p className="today__clear">{needsReady ? t.allClear : t.looking}</p>
          ) : (
            <ul className="today__needlist">
              {needs.map((n) => {
                const m = byId.get(n.memoryId);
                return m ? <NeedCard key={n.key} need={n} memory={m} ruleTitles={ruleTitles} steps={steps} onOpen={onOpen} onDone={onDone} onResume={onResume} /> : null;
              })}
            </ul>
          )}
          {dealtWith.length > 0 && (
            <>
              <h3 className="today__donehead">
                {t.done}
                <span className="section__count">{dealtWith.length}</span>
              </h3>
              <ul className="donelist">
                {dealtWith.map((c) => {
                  const from = t.from(byId.get(c.memoryId)!.title, formatTime(c.at));
                  return (
                    <li key={c.key} className="donerow" data-memory={c.memoryId} title={`${c.text}\n${from}`}>
                      <CheckIcon />
                      <span className="donerow__text ellipsis">{c.text}</span>
                      <span className="donerow__when">{formatTime(c.at)}</span>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </section>
        <div className="today__groups">
          {groups.map((g) => (
            <section key={g.label} className="section">
              <h2 className="section__heading">
                {g.label !== "" && <span className={`label-dot label-dot--${g.label}`} aria-hidden="true" />}
                {g.label === "" ? t.stillWorking : (strings.labelPlural[g.label] ?? names.get(g.label) ?? g.label)}
                <span className="section__count">{g.items.length}</span>
              </h2>
              <ul className="today__cards">
                {g.items.map((m) => (
                  <Card key={m.id} memory={m} onOpen={onOpen} />
                ))}
              </ul>
            </section>
          ))}
        </div>
      </div>
    </article>
  );
}
