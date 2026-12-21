import type { LabelInfo, MemorySummary } from "../api/types";
import { formatDuration, formatTime, listJoin } from "../lib/format";
import { groupByLabel, type Need } from "../lib/today";
import { strings } from "../strings";

interface Props {
  /** Local "YYYY-MM-DD" of the day on show. */
  day: string;
  /** That day's memories, newest first. */
  memories: MemorySummary[];
  labels: LabelInfo[];
  needs: Need[];
  /** False until every memory of the day was read for its to-dos and voices. */
  needsReady: boolean;
  onOpen: (id: string) => void;
  onDone: (key: string) => void;
  onResume: (id: string) => void;
}

function weekday(day: string): string {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d).toLocaleDateString(undefined, { weekday: "long" });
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

function NeedCard({ need, memory, onOpen, onDone, onResume }: { need: Need; memory: MemorySummary } & Pick<Props, "onOpen" | "onDone" | "onResume">) {
  const t = strings.today;
  const from = t.from(memory.title, formatTime(memory.when));
  const kind =
    need.kind === "failed" ? t.kindFailed
    : need.kind === "action" ? t.kindAction
    : need.kind === "reminder" ? t.kindReminder
    : t.kindVoice;
  const text =
    need.kind === "failed" ? memory.title
    : need.kind === "action" ? need.text
    : need.kind === "reminder" ? (need.text ?? memory.summary ?? memory.title)
    : t.newVoice(spokenDuration(need.talk_ms));
  return (
    <li className={`need need--${need.kind}`}>
      <div className="need__kind">
        <span className="need__dot" aria-hidden="true" />
        {kind}
      </div>
      <div className="need__text">{text}</div>
      <div className="need__from ellipsis" title={from}>
        {need.kind === "failed" ? formatTime(memory.when) : need.kind === "voice" ? t.nameOnce : from}
      </div>
      <div className="need__actions">
        {need.kind === "failed" ? (
          <button type="button" className="btn btn--primary btn--small" onClick={() => onResume(memory.id)}>
            {strings.detail.failedRetry}
          </button>
        ) : need.kind === "voice" ? (
          <button type="button" className="btn btn--primary btn--small" onClick={() => onOpen(memory.id)}>
            {t.openAndName}
          </button>
        ) : (
          <button type="button" className="btn btn--primary btn--small" onClick={() => onDone(need.key)}>
            {t.done}
          </button>
        )}
        {need.kind === "voice" ? (
          <button type="button" className="btn btn--quiet btn--small" onClick={() => onDone(need.key)}>
            {t.skip}
          </button>
        ) : (
          <button type="button" className="btn btn--quiet btn--small" onClick={() => onOpen(memory.id)}>
            {t.open}
          </button>
        )}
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
      <button type="button" className="daycard" onClick={() => onOpen(memory.id)}>
        <span className="daycard__title">{memory.title}</span>
        {body && <span className={`daycard__body${pending ? " faint" : ""}`}>{body}</span>}
        <span className="daycard__meta">{meta}</span>
      </button>
    </li>
  );
}

/**
 * The newest day at a glance: the few things that still want an answer on the
 * left, and every memory of the day as a card, sorted by label, on the right.
 */
export function Today({ day, memories, labels, needs, needsReady, onOpen, onDone, onResume }: Props) {
  const t = strings.today;
  const byId = new Map(memories.map((m) => [m.id, m]));
  const groups = groupByLabel(memories, labels.map((l) => l.id));
  const total = memories.reduce((sum, m) => sum + m.duration_ms, 0);
  const fromDroplet = memories.filter((m) => m.source_kind === "droplet").length;
  return (
    <article className="today" aria-label={strings.rail.today}>
      <header className="today__header">
        <div className="wordmark">{strings.wordmark}</div>
        <h1 className="today__title">{t.title(weekday(day))}</h1>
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
                return m ? <NeedCard key={n.key} need={n} memory={m} onOpen={onOpen} onDone={onDone} onResume={onResume} /> : null;
              })}
            </ul>
          )}
        </section>
        <div className="today__groups">
          {groups.map((g) => (
            <section key={g.label} className="section">
              <h2 className="section__heading">
                {g.label !== "" && <span className={`label-dot label-dot--${g.label}`} aria-hidden="true" />}
                {g.label === "" ? t.stillWorking : (strings.labelPlural[g.label] ?? g.label)}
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
