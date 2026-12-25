import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import type { KnownVoice, LabelInfo, Memory, MemoryDetail, MemoryStatus, MemorySummary, ModelStatus, RuleActivity, SpeakerInfo } from "../api/types";
import { addedGroups } from "../lib/addedBy";
import { formatDateTime, formatDuration } from "../lib/format";
import type { Landing } from "../lib/moments";
import { keptOf, lengthText, pressOf } from "../lib/press";
import { speakerColors } from "../lib/speakers";
import { strings } from "../strings";
import { WarningIcon } from "./Icons";
import { Markdown } from "./Markdown";
import { todosOf } from "../lib/today";
import { RanItem } from "./Today";
import { Player, type PlayerHandle, type StripPart } from "./Player";
import { SpeakerChips, SpeakerPopover } from "./Speakers";
import { Transcript } from "./Transcript";

interface Props {
  detail: MemoryDetail;
  summary: MemorySummary | undefined;
  labels: LabelInfo[];
  models: ModelStatus[];
  audioUrl: (path: string) => string;
  playbackAudio: (id: string) => Promise<string | null>;
  /** The library is a protected one, whose recordings the app does not play yet. */
  protectedLibrary?: boolean;
  player: RefObject<PlayerHandle | null>;
  onSetTitle: (id: string, title: string) => Promise<void>;
  onSetLabel: (id: string, label: string, on: boolean | null) => Promise<void>;
  voices: KnownVoice[];
  onNameSpeaker: (id: string, speaker: string, name: string) => Promise<void>;
  onRenameVoice: (voice: string, name: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
  /** A tag was clicked: list every memory that carries it. */
  onTag: (tag: string) => void;
  onResume: (id: string) => Promise<void>;
  onReveal: (path: string) => void;
  /** Tick a to-do of the memory off, or untick it. */
  onDone: (id: string, todo: string, on: boolean) => void;
  /** What rules did to this memory, newest first. */
  ran: RuleActivity[];
  onUndoRule: (id: string, rule: string) => void;
  /** The moment a search opened this memory at. */
  found?: Landing | null;
  /** Audio started playing. */
  onPlayed?: () => void;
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

/**
 * The labels as toggles: filled when on. A click sets it by hand (Lake learns
 * from that); "Let Lake decide" hands every hand-set label back.
 */
function LabelBar({
  memory,
  labels,
  busy,
  onSet,
}: {
  memory: Memory;
  labels: LabelInfo[];
  busy: boolean;
  onSet: (label: string, on: boolean | null) => void;
}) {
  const d = strings.detail;
  const overridden = Object.keys(memory.label_overrides);
  const scores = new Map(memory.routing.map((r) => [r.label, r]));
  const unsorted = memory.routing.length === 0 && memory.stages.route?.state === "pending";
  return (
    <div className="labels" role="group" aria-label={d.labelsLabel}>
      {labels.map((l) => {
        const on = memory.labels.includes(l.id);
        const byHand = l.id in memory.label_overrides;
        const r = scores.get(l.id);
        const hint = [
          l.description,
          r ? d.lakeScore(Math.round(r.score * 100), r.on) : null,
          byHand ? d.setByYou : null,
        ]
          .filter(Boolean)
          .join("\n");
        return (
          <button
            key={l.id}
            type="button"
            className={`label-toggle label-toggle--${l.id}${on ? " label-toggle--on" : ""}${byHand ? " label-toggle--hand" : ""}`}
            aria-pressed={on}
            title={hint}
            disabled={busy}
            onClick={() => {
              // Back to Lake's own verdict when that is what the click asks for.
              const lake = r?.on ?? memory.hook_labels.includes(l.id);
              onSet(l.id, byHand && lake === !on ? null : !on);
            }}
          >
            <span className={`label-dot label-dot--${l.id}`} aria-hidden="true" />
            {l.name}
          </button>
        );
      })}
      {overridden.length > 0 ? (
        <button
          type="button"
          className="btn btn--quiet btn--small labels__reset"
          disabled={busy}
          title={d.letLakeDecideHint}
          onClick={() => overridden.forEach((id) => onSet(id, null))}
        >
          {d.letLakeDecide}
        </button>
      ) : unsorted ? (
        <span className="labels__note">{d.unsorted}</span>
      ) : null}
    </div>
  );
}

/** The passages behind each label that is on, each one a jump into the audio. */
function Why({ memory, labels, onSeek }: { memory: Memory; labels: LabelInfo[]; onSeek: (ms: number) => void }) {
  const names = new Map(labels.map((l) => [l.id, l.name]));
  const rows = memory.routing.filter((r) => r.on && r.evidence && memory.labels.includes(r.label));
  if (rows.length === 0) return null;
  return (
    <section className="section">
      <h2 className="section__heading">{strings.detail.why}</h2>
      <ul className="why">
        {rows.map((r) => {
          const ev = r.evidence!;
          const body = (
            <>
              <span className="why__label">
                <span className={`label-dot label-dot--${r.label}`} aria-hidden="true" />
                {names.get(r.label) ?? r.label}
              </span>
              <span className="why__text">“{ev.text}”</span>
              {ev.start_ms != null && <span className="why__time mono">{formatDuration(ev.start_ms)}</span>}
            </>
          );
          return (
            <li key={r.label}>
              {ev.start_ms != null ? (
                <button type="button" className="why__row" title={strings.detail.playFrom} onClick={() => onSeek(ev.start_ms!)}>
                  {body}
                </button>
              ) : (
                <div className="why__row">{body}</div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** Everything Lake knows about how a memory was made, for the curious. */
function Details({ memory, transcript, dir }: { memory: Memory; transcript: MemoryDetail["transcript"]; dir: string }) {
  const d = strings.detail.details;
  const stageOrder = ["copy", "decode", "transcribe", "speakers", "route", "enrich", "write", "export", "hooks"];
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
    [
      d.router,
      memory.provenance.router
        ? `${memory.provenance.router}${memory.provenance.route_ms != null ? ` · ${d.routeMs(memory.provenance.route_ms)}` : ""}`
        : null,
    ],
    [
      d.scores,
      memory.routing.length ? memory.routing.map((r) => `${r.label} ${Math.round(r.score * 100)}%`).join(", ") : null,
    ],
    [d.setByYou, Object.keys(memory.label_overrides).length
      ? Object.entries(memory.label_overrides).map(([k, v]) => `${k} ${v ? d.on : d.off}`).join(", ")
      : null],
    [d.hookLabels, memory.hook_labels.length ? memory.hook_labels.join(", ") : null],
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

export function Detail({ detail, summary, labels, models, audioUrl, playbackAudio, protectedLibrary = false, player, onSetTitle, onSetLabel, voices, onNameSpeaker, onRenameVoice, onDelete, onTag, onResume, onReveal, onDone, ran, onUndoRule, found = null, onPlayed }: Props) {
  const { memory, transcript, peaks, audio_path, dir } = detail;
  const todos = todosOf(memory);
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
  const [busy, setBusy] = useState(false);
  // what rules added sits on a tab of its own; a memory without any has no tabs
  const additions = memory.additions ?? [];
  // null is the recording; otherwise whose additions: "claude", "chatgpt", or "" for a rule's own
  const [tab, setTab] = useState<{ memory: string; added: string | null }>({ memory: memory.id, added: null });
  const groups = addedGroups(additions);
  const shownGroup = tab.memory === memory.id && tab.added !== null ? groups.find((g) => g.by === tab.added) : undefined;
  const onAdded = shownGroup !== undefined;

  const status = statusOf(memory, summary);
  const durationMs = peaks?.duration_ms || memory.duration_ms;
  // The player gets the file Lake prepared for it (compressed audio as WAV, so
  // a time is an exact place in the file); the memory's own audio if that fails.
  const [playPath, setPlayPath] = useState<string | null>(null);
  useEffect(() => {
    if (!audio_path) return;
    let live = true;
    playbackAudio(memory.id)
      .catch(() => null)
      .then((p) => {
        if (live) setPlayPath(p ?? audio_path);
      });
    return () => {
      live = false;
    };
  }, [memory.id, audio_path, playbackAudio]);
  const src = audio_path && playPath ? audioUrl(playPath) : null;
  const sourceName = summary?.source_name ?? memory.source.original_name ?? memory.source.file ?? null;
  const when = memory.started_at ?? memory.created_at;
  // a Droplet clip: where its button was pressed, and what it kept around that
  const pressMs = pressOf(memory);
  const kept = pressMs === null ? null : keptOf(pressMs, durationMs);

  const strip = useMemo<StripPart[]>(() => {
    const colorOf = speakerColors(detail.speakers ?? []);
    const parts: StripPart[] = [];
    for (const seg of transcript?.segments ?? []) {
      const color = seg.speaker_id ? colorOf.get(seg.speaker_id) : undefined;
      if (color) parts.push({ start_ms: seg.start_ms, end_ms: seg.end_ms, color });
    }
    return parts;
  }, [transcript, detail.speakers]);

  const onTime = useCallback((ms: number) => setCurrentMs(ms), []);
  const seek = useCallback((ms: number) => player.current?.seek(ms), [player]);

  // A search result opens the memory on its moment; once the audio is there, the player goes to it.
  const landed = useRef<number | null>(null);
  useEffect(() => {
    if (!found || !src || landed.current === found.turn) return;
    landed.current = found.turn;
    if (found.play) player.current?.playFrom(found.start_ms);
    else player.current?.seek(found.start_ms);
  }, [found, src, player]);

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
        {kept && (
          <div className="detail__press">
            {strings.detail.kept(kept.before_ms > 0 ? lengthText(kept.before_ms) : null, kept.after_ms > 0 ? lengthText(kept.after_ms) : null)}
          </div>
        )}
        {transcript && (
          <LabelBar memory={memory} labels={labels} busy={busy} onSet={(l, on) => void run(() => onSetLabel(memory.id, l, on))} />
        )}
        {memory.tags.length > 0 && (
          <div className="tags" role="group" aria-label={strings.tags.label}>
            {memory.tags.map((tag) => (
              <button key={tag} type="button" className="tag" title={strings.tags.search(tag)} onClick={() => onTag(tag)}>
                #{tag}
              </button>
            ))}
          </div>
        )}
        <SpeakerChips speakers={speakers} colors={colors} active={naming?.speaker.id ?? null} onOpen={openSpeaker} />
      </header>

      <Player ref={player} strip={strip} ticks={found?.ticks} pressMs={pressMs} src={src} unavailable={protectedLibrary ? strings.detail.audioLocked : undefined} peaks={peaks} durationMs={durationMs} onTime={onTime} onPlayed={onPlayed} />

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

      {additions.length > 0 && (
        <div className="tabs" role="tablist" aria-label={strings.detail.tabs}>
          <button type="button" role="tab" aria-selected={!onAdded} className="tabs__tab" onClick={() => setTab({ memory: memory.id, added: null })}>
            {strings.detail.tabMemory}
          </button>
          {groups.map((g) => (
            <button key={g.by} type="button" role="tab" aria-selected={shownGroup?.by === g.by} className="tabs__tab" onClick={() => setTab({ memory: memory.id, added: g.by })}>
              {g.items.length === 1 ? g.label : `${g.label} (${g.items.length})`}
            </button>
          ))}
        </div>
      )}

      {shownGroup?.items.map((a) => (
        <section key={a.id} className="section" role="tabpanel">
          <h2 className="section__heading">{a.title || strings.detail.addedUntitled}</h2>
          <Markdown text={a.text} />
          <p className="faint added__when">{strings.detail.addedAt(formatDateTime(a.at))}</p>
        </section>
      ))}

      {!onAdded && (
        <>
      {(memory.summary || status === "labelling") && (
        <section className="section">
          <h2 className="section__heading">{strings.detail.summary}</h2>
          <p className="summary">{memory.summary ?? strings.detail.labelling}</p>
        </section>
      )}

      <Why memory={memory} labels={labels} onSeek={seek} />

      {todos.length > 0 && (
        <section className="section">
          <h2 className="section__heading">{strings.detail.actions}</h2>
          <ul className="checklist">
            {todos.map((a, i) => {
              const ticked = a in (memory.done ?? {});
              return (
                <li key={i} className={`checklist__item${ticked ? " checklist__item--done" : ""}`}>
                  <input
                    id={`action-${memory.id}-${i}`}
                    type="checkbox"
                    checked={ticked}
                    onChange={(e) => onDone(memory.id, a, e.target.checked)}
                  />
                  <label htmlFor={`action-${memory.id}-${i}`}>
                    <span>{a}</span>
                  </label>
                </li>
              );
            })}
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
            media={memory.media_parts}
            found={found}
            pressMs={pressMs}
          />
        </section>
      )}

      {/* what the person took back is no longer something a rule did */}
      {ran.some((a) => !a.undone) && (
        <section className="section">
          <h2 className="section__heading">{strings.rules.activity}</h2>
          <ul className="ranlist">
            {ran.filter((a) => !a.undone).map((a, i) => (
              <RanItem key={`${a.rule}/${i}`} ran={a} onUndo={onUndoRule} />
            ))}
          </ul>
        </section>
      )}

        </>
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
