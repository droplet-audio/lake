import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { Category, KnownVoice, Memory, MemoryDetail, MemoryStatus, MemorySummary, ModelStatus, SpeakerInfo } from "../api/types";
import { formatDateTime, formatDuration } from "../lib/format";
import { speakerColors } from "../lib/speakers";
import { strings } from "../strings";
import { WarningIcon } from "./Icons";
import { Player, type PlayerHandle } from "./Player";
import { SpeakerChips, SpeakerPopover } from "./Speakers";
import { Transcript } from "./Transcript";

interface Props {
  detail: MemoryDetail;
  summary: MemorySummary | undefined;
  categories: Category[];
  models: ModelStatus[];
  audioUrl: (path: string) => string;
  player: RefObject<PlayerHandle | null>;
  onSetTitle: (id: string, title: string) => Promise<void>;
  onSetCategory: (id: string, category: string) => Promise<void>;
  voices: KnownVoice[];
  onNameSpeaker: (id: string, speaker: string, name: string) => Promise<void>;
  onRenameVoice: (voice: string, name: string) => Promise<void>;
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

/** Everything Lake knows about how a memory was made, for the curious. */
function Details({ memory, transcript, dir }: { memory: Memory; transcript: MemoryDetail["transcript"]; dir: string }) {
  const d = strings.detail.details;
  const stageOrder = ["copy", "decode", "transcribe", "speakers", "enrich", "write", "export", "hooks"];
  const stages = stageOrder.filter((k) => memory.stages[k]).map((k) => [k, memory.stages[k]] as const);
  const processedAt = stages.map(([, v]) => v.at).sort().at(-1);
  const secs = memory.provenance.transcribe_seconds;
  const rows: [string, string | null | undefined][] = [
    [d.processed, processedAt ? formatDateTime(processedAt) : null],
    [d.engine, transcript?.engine ?? memory.provenance.transcriber],
    [d.model, transcript?.model ?? memory.provenance.transcriber_model],
    [
      d.transcribeTime,
      secs != null
        ? `${d.transcribeSeconds(secs)}${secs > 0 ? ` · ${d.speed(memory.duration_ms / 1000 / secs)}` : ""}`
        : null,
    ],
    [
      d.speakers,
      memory.provenance.diarizer
        ? `${memory.provenance.diarizer}${
            memory.provenance.diarize_seconds != null
              ? ` · ${d.transcribeSeconds(memory.provenance.diarize_seconds)}`
              : ""
          }`
        : null,
    ],
    [d.language, memory.language ? strings.detail.language(memory.language) : null],
    [d.classifier, memory.provenance.classifier],
    [
      d.categorySource,
      memory.category_source
        ? `${d.categoryBy[memory.category_source]}${
            memory.category_source === "lake" && memory.category_confidence != null
              ? ` · ${d.confidence(Math.round(memory.category_confidence * 100))}`
              : ""
          }`
        : null,
    ],
    [d.source, memory.source.original_name ?? memory.source.file],
    [d.originalPath, memory.source.original_path],
    [d.folder, dir],
    [d.consent, memory.consent],
    [d.exports, memory.exports.length ? memory.exports.map((e) => e.path).join(", ") : null],
    [d.lakeVersion, memory.provenance.lake_version],
    [d.id, memory.id],
  ];
  return (
    <dl className="details">
      {rows
        .filter(([, v]) => v)
        .map(([k, v]) => (
          <div key={k} className="details__row">
            <dt>{k}</dt>
            <dd className="ellipsis" title={v ?? ""}>
              {v}
            </dd>
          </div>
        ))}
      <div className="details__row">
        <dt>{d.stages}</dt>
        <dd>
          <ul className="details__stages">
            {stages.map(([k, v]) => (
              <li key={k} className={`details__stage details__stage--${v.state}`} title={v.error ?? ""}>
                <span className="mono">{k}</span> {v.state} <span className="faint">{formatDateTime(v.at)}</span>
              </li>
            ))}
          </ul>
        </dd>
      </div>
    </dl>
  );
}

export function Detail({ detail, summary, categories, models, audioUrl, player, onSetTitle, onSetCategory, voices, onNameSpeaker, onRenameVoice, onDelete, onResume, onReveal }: Props) {
  const { memory, transcript, peaks, audio_path, dir } = detail;
  const speakers = detail.speakers ?? [];
  const colors = speakerColors(speakers);
  const [naming, setNaming] = useState<{ speaker: SpeakerInfo; anchor: HTMLElement } | null>(null);
  const openSpeaker = useCallback((speaker: SpeakerInfo, anchor: HTMLElement) => {
    setNaming((cur) => (cur && cur.speaker.id === speaker.id && cur.anchor === anchor ? null : { speaker, anchor }));
  }, []);
  // (Detail is keyed by memory id, so another memory starts with it closed.)
  const closeNaming = useCallback(() => setNaming(null), []);
  const [currentMs, setCurrentMs] = useState(0);
  const [confirming, setConfirming] = useState(false);
  const [showDetails, setShowDetails] = useState(false);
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

  const modelId = transcript?.model ?? memory.provenance.transcriber_model;
  const modelName = modelId ? (models.find((m) => m.spec.id === modelId)?.spec.name ?? modelId) : null;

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
        <SpeakerChips speakers={speakers} colors={colors} active={naming?.speaker.id ?? null} onOpen={openSpeaker} />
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
          <Transcript
            transcript={transcript}
            currentMs={currentMs}
            onSeek={seek}
            speakers={speakers}
            colors={colors}
            onSpeaker={openSpeaker}
          />
        </section>
      )}

      {naming && (
        <SpeakerPopover
          key={naming.speaker.id}
          speaker={speakers.find((x) => x.id === naming.speaker.id) ?? naming.speaker}
          anchor={naming.anchor}
          all={speakers}
          voices={voices}
          onName={(name) => onNameSpeaker(memory.id, naming.speaker.id, name)}
          onRename={onRenameVoice}
          onClose={closeNaming}
        />
      )}

      {showDetails && <Details memory={memory} transcript={transcript} dir={dir} />}

      <footer className="detail__footer">
        <span className="detail__provenance ellipsis" title={modelId ?? undefined}>
          {modelName ? strings.detail.provenance(modelName) : strings.detail.provenanceUnknown}
        </span>
        <button
          type="button"
          className="btn btn--quiet btn--small"
          aria-expanded={showDetails}
          onClick={() => setShowDetails((v) => !v)}
        >
          {showDetails ? strings.detail.hideDetails : strings.detail.seeDetails}
        </button>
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
