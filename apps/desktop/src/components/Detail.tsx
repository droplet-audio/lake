import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { Category, Memory, MemoryDetail, MemoryStatus, MemorySummary } from "../api/types";
import { formatDateTime, formatDuration } from "../lib/format";
import { strings } from "../strings";
import { WarningIcon } from "./Icons";
import { Player, type PlayerHandle } from "./Player";
import { Transcript } from "./Transcript";

interface Props {
  detail: MemoryDetail;
  summary: MemorySummary | undefined;
  categories: Category[];
  audioUrl: (path: string) => string;
  player: RefObject<PlayerHandle | null>;
  onSetTitle: (id: string, title: string) => Promise<void>;
  onSetCategory: (id: string, category: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
  onResume: (id: string) => Promise<void>;
  onReveal: (path: string) => void;
}

function statusOf(memory: Memory, summary: MemorySummary | undefined): MemoryStatus {
  if (summary) return summary.status;
  const stages = Object.values(memory.stages);
  if (stages.some((s) => s.state === "failed")) return "failed";
  if (memory.stages.transcribe?.state !== "done") return "transcribing";
  if (memory.stages.enrich?.state !== "done") return "labelling";
  return "done";
}

function failureOf(memory: Memory): string | null {
  for (const s of Object.values(memory.stages)) if (s.state === "failed") return s.error ?? null;
  return null;
}

function TitleEditor({ title, onSave }: { title: string; onSave: (t: string) => Promise<void> }) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(title);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) inputRef.current?.select();
  }, [editing]);

  const commit = async () => {
    const next = draft.trim();
    setEditing(false);
    if (next && next !== title) await onSave(next);
  };

  if (editing) {
    return (
      <input
        ref={inputRef}
        className="detail__title-input"
        value={draft}
        aria-label={strings.detail.titleLabel}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void commit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            setDraft(title);
            setEditing(false);
          }
        }}
      />
    );
  }
  return (
    <button
      type="button"
      className="detail__title ellipsis"
      title={strings.detail.titleHint}
      aria-label={`${strings.detail.titleLabel}: ${title}`}
      onClick={() => setEditing(true)}
    >
      {title}
    </button>
  );
}

export function Detail({ detail, summary, categories, audioUrl, player, onSetTitle, onSetCategory, onDelete, onResume, onReveal }: Props) {
  const { memory, transcript, peaks, audio_path, dir } = detail;
  const [currentMs, setCurrentMs] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const [done, setDone] = useState<Set<number>>(() => new Set());
  const [busy, setBusy] = useState(false);

  const status = statusOf(memory, summary);
  const durationMs = peaks?.duration_ms || memory.duration_ms;
  const src = audio_path ? audioUrl(audio_path) : null;
  const sourceName = summary?.source_name ?? memory.source.original_name ?? memory.source.file ?? null;
  const when = memory.started_at ?? memory.created_at;

  const categoryNames = categories.map((c) => c.name);
  if (memory.category && !categoryNames.includes(memory.category)) categoryNames.push(memory.category);

  const onTime = useCallback((ms: number) => setCurrentMs(ms), []);
  const seek = useCallback((ms: number) => player.current?.seek(ms), [player]);

  const guess =
    memory.category_source === "lake"
      ? memory.category_confidence != null
        ? strings.detail.guess(Math.round(memory.category_confidence * 100))
        : strings.detail.guessNoConfidence
      : null;

  const engine = transcript?.engine ?? memory.provenance.transcriber;
  const model = transcript?.model ?? memory.provenance.transcriber_model;

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } finally {
      setBusy(false);
    }
  };

  return (
    <article className="detail__inner" aria-label={strings.a11y.detail}>
      <header className="detail__header">
        <TitleEditor key={memory.title} title={memory.title} onSave={(t) => onSetTitle(memory.id, t)} />
        <div className="detail__meta">
          <span>{formatDateTime(when)}</span>
          {memory.start_estimated && <span className="faint">({strings.detail.estimatedStart})</span>}
          <span className="sep" />
          <span className="mono">{formatDuration(memory.duration_ms)}</span>
          {sourceName && (
            <>
              <span className="sep" />
              <span className="ellipsis" title={sourceName}>
                {strings.detail.source(sourceName)}
              </span>
            </>
          )}
          {memory.language && (
            <>
              <span className="sep" />
              <span>{strings.detail.language(memory.language)}</span>
            </>
          )}
        </div>
        <div className="detail__category">
          <select
            className="select"
            aria-label={strings.detail.categoryLabel}
            value={memory.category ?? ""}
            disabled={busy}
            onChange={(e) => {
              const v = e.target.value;
              if (v) void run(() => onSetCategory(memory.id, v));
            }}
          >
            {!memory.category && (
              <option value="" disabled>
                {strings.detail.noCategory}
              </option>
            )}
            {categoryNames.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
          {guess && <span className="detail__guess">{guess}</span>}
        </div>
      </header>

      <Player ref={player} src={src} peaks={peaks} durationMs={durationMs} onTime={onTime} />

      {status === "failed" ? (
        <div className="state state--failed">
          <span className="state__title">
            <WarningIcon />
            {strings.detail.failedTitle}
          </span>
          {failureOf(memory) && <span>{failureOf(memory)}</span>}
          <button type="button" className="btn" disabled={busy} onClick={() => void run(() => onResume(memory.id))}>
            {strings.detail.failedRetry}
          </button>
        </div>
      ) : status === "transcribing" && !transcript ? (
        <div className="state">{strings.detail.transcribing}</div>
      ) : null}

      {(memory.summary || status === "labelling") && (
        <section className="section">
          <h2 className="section__heading">{strings.detail.summary}</h2>
          <p className="summary">{memory.summary ?? strings.detail.labelling}</p>
        </section>
      )}

      {memory.actions.length > 0 && (
        <section className="section">
          <h2 className="section__heading">{strings.detail.actions}</h2>
          <ul className="checklist">
            {memory.actions.map((a, i) => (
              <li key={i} className={`checklist__item${done.has(i) ? " checklist__item--done" : ""}`}>
                <input
                  id={`action-${memory.id}-${i}`}
                  type="checkbox"
                  checked={done.has(i)}
                  onChange={(e) => {
                    const next = new Set(done);
                    if (e.target.checked) next.add(i);
                    else next.delete(i);
                    setDone(next);
                  }}
                />
                <label htmlFor={`action-${memory.id}-${i}`}>
                  <span>{a}</span>
                </label>
              </li>
            ))}
          </ul>
        </section>
      )}

      {transcript && transcript.segments.length > 0 && (
        <section className="section">
          <h2 className="section__heading">{strings.detail.transcript}</h2>
          <Transcript transcript={transcript} currentMs={currentMs} onSeek={seek} />
        </section>
      )}

      <footer className="detail__footer">
        <span className="detail__provenance ellipsis">
          {engine && model ? strings.detail.provenance(engine, model) : strings.detail.provenanceUnknown}
          {memory.provenance.transcribe_seconds != null && engine && (
            <> {strings.detail.transcribeSeconds(memory.provenance.transcribe_seconds)}</>
          )}
        </span>
        <button type="button" className="btn btn--quiet btn--small" onClick={() => onReveal(dir)}>
          {strings.detail.showFiles}
        </button>
        {confirming ? (
          <span className="confirm" role="alertdialog" aria-label={strings.detail.deleteConfirm}>
            <span>{strings.detail.deleteConfirm}</span>
            <button
              type="button"
              className="btn btn--small btn--danger"
              disabled={busy}
              onClick={() => void run(() => onDelete(memory.id))}
            >
              {strings.detail.deleteYes}
            </button>
            <button type="button" className="btn btn--quiet btn--small" autoFocus onClick={() => setConfirming(false)}>
              {strings.detail.deleteNo}
            </button>
          </span>
        ) : (
          <button type="button" className="btn btn--quiet btn--small btn--danger" onClick={() => setConfirming(true)}>
            {strings.detail.delete}
          </button>
        )}
      </footer>
    </article>
  );
}
