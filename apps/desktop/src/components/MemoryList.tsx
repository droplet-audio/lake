import { memo, useEffect, useRef } from "react";
import type { MemorySummary, ProgressEvent } from "../api/types";
import { writers } from "../lib/addedBy";
import { dayKey, dayLabel, formatDuration, formatTime, listJoin } from "../lib/format";
import { strings } from "../strings";
import { ClaudeLogo, DotIcon, OpenAILogo, WarningIcon } from "./Icons";

export interface RowItem {
  memory: MemorySummary;
  snippet?: string;
}

interface Props {
  rows: RowItem[];
  grouped: boolean;
  selectedId: string | null;
  progress: Record<string, ProgressEvent>;
  /** Names of labels that are not Lake's own four, by id. */
  labelNames: ReadonlyMap<string, string>;
  /** The memories picked to act on together (lib/selection). */
  picked: ReadonlySet<string>;
  /** A click: plain opens the memory, with Cmd/Ctrl it joins or leaves the pick, with Shift the pick runs up to it. */
  onPick: (id: string, how: PickHow) => void;
}

export type PickHow = "one" | "toggle" | "range";

/** Renders a search snippet whose matches are wrapped in `[` and `]`. */
function Snippet({ text }: { text: string }) {
  const parts = text.split(/(\[[^\]]*\])/);
  return (
    <span className="row__snippet">
      {parts.map((p, i) =>
        p.startsWith("[") && p.endsWith("]") ? <mark key={i}>{p.slice(1, -1)}</mark> : <span key={i}>{p}</span>,
      )}
    </span>
  );
}

interface RowProps {
  memory: MemorySummary;
  snippet?: string;
  selected: boolean;
  picked: boolean;
  tabbable: boolean;
  progress?: ProgressEvent;
  names: ReadonlyMap<string, string>;
  onPick: (id: string, how: PickHow) => void;
}

/** A small mark for each service that added to a memory. Lake's own marks, not the services' logos. */
export function AddedMarks({ by, className }: { by: string[] | undefined; className: string }) {
  const marks = writers(by);
  if (marks.length === 0) return null;
  return (
    <span className={className}>
      {marks.map((w) => (
        <span key={w.id} className={`by-mark by-mark--${w.id}`} role="img" aria-label={strings.detail.addedMark(w.name)} title={strings.detail.addedMark(w.name)}>
          {w.id === "claude" ? <ClaudeLogo className="by-mark__logo" /> : <OpenAILogo className="by-mark__logo" />}
        </span>
      ))}
    </span>
  );
}

const MemoryRow = memo(function MemoryRow({ memory, snippet, selected, picked, tabbable, progress, names, onPick }: RowProps) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (selected) ref.current?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const pending = memory.status === "transcribing" || memory.status === "labelling";
  const failed = memory.status === "failed";
  const done = !pending && !failed;
  const labelNames = done ? listJoin(memory.labels.map((id) => strings.labelName[id] ?? names.get(id) ?? id)) : "";
  const facts = [formatTime(memory.when), formatDuration(memory.duration_ms), listJoin(memory.people)].filter(Boolean).join(" · ");
  const className = ["row", selected ? "row--selected" : "", picked ? "row--picked" : "", pending ? "row--pending" : "", failed ? "row--failed" : ""]
    .filter(Boolean)
    .join(" ");

  return (
    <div
      ref={ref}
      role="option"
      aria-selected={selected || picked}
      tabIndex={tabbable ? 0 : -1}
      className={className}
      data-memory={memory.id}
      onClick={(e) => onPick(memory.id, e.metaKey || e.ctrlKey ? "toggle" : e.shiftKey ? "range" : "one")}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          onPick(memory.id, "one");
        }
      }}
    >
      <span className="row__bar" title={labelNames || undefined}>
        {done && memory.labels.map((id) => <span key={id} className={`label-dot--${id}`} />)}
      </span>
      {done && <AddedMarks by={memory.added_by} className="row__by" />}
      <span className="row__title ellipsis" title={memory.title}>
        {memory.title}
      </span>
      <span className="row__meta">
        {failed ? (
          <span className="row__warning">
            <WarningIcon />
            {strings.list.failed}
          </span>
        ) : pending ? (
          <span className="row__status">
            <DotIcon />
            {memory.status === "labelling"
              ? strings.list.labelling
              : progress
                ? strings.list.transcribing
                : strings.list.waiting}
          </span>
        ) : (
          labelNames && <span className="visually-hidden">{labelNames}</span>
        )}
        <span className="row__facts ellipsis" title={facts}>
          {facts}
        </span>
      </span>
      {snippet ? (
        <span className="row__summary ellipsis">
          <Snippet text={snippet} />
        </span>
      ) : pending ? (
        progress?.message && (
          <span className="row__summary ellipsis faint">{progress.message}</span>
        )
      ) : (
        memory.summary && (
          <span className="row__summary ellipsis" title={memory.summary}>
            {memory.summary}
          </span>
        )
      )}
    </div>
  );
});

export function MemoryList({ rows, grouped, selectedId, progress, labelNames, picked, onPick }: Props) {
  const groups: { key: string; label: string; items: RowItem[] }[] = [];
  if (grouped) {
    for (const row of rows) {
      const key = dayKey(row.memory.when);
      const last = groups[groups.length - 1];
      if (last && last.key === key) last.items.push(row);
      else groups.push({ key, label: dayLabel(key), items: [row] });
    }
  } else {
    groups.push({ key: "results", label: strings.list.results, items: rows });
  }

  let first = true;
  return (
    <div role="listbox" aria-multiselectable="true" aria-label={strings.a11y.list}>
      {groups.map((g) => (
        <section key={g.key}>
          <div className="list__day">{g.label}</div>
          {g.items.map((row) => {
            const tabbable = selectedId ? row.memory.id === selectedId : first;
            first = false;
            return (
              <MemoryRow
                key={row.memory.id}
                memory={row.memory}
                snippet={row.snippet}
                selected={row.memory.id === selectedId}
                tabbable={tabbable}
                progress={progress[row.memory.id]}
                picked={picked.has(row.memory.id)}
                names={labelNames}
                onPick={onPick}
              />
            );
          })}
        </section>
      ))}
    </div>
  );
}
