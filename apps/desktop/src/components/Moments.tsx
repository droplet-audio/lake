import { memo, useEffect, useRef } from "react";
import type { MemorySummary, Moment, SearchHit } from "../api/types";
import { formatAgo, formatDay, formatDuration } from "../lib/format";
import { groupHits, quoteParts } from "../lib/moments";
import { strings } from "../strings";
import { PlayIcon } from "./Icons";
import type { PickHow } from "./MemoryList";

interface Props {
  hits: SearchHit[];
  memories: ReadonlyMap<string, MemorySummary>;
  /** The search has more than one word, so "all of them" means something. */
  severalWords: boolean;
  selectedId: string | null;
  /** Where the open memory landed, to show which moment of it is open. */
  openAt: number | null;
  picked: ReadonlySet<string>;
  /** Cmd/Ctrl and Shift clicks pick memories, as in the list of memories. */
  onPick: (id: string, how: PickHow) => void;
  /** Open the memory at this moment, and play from it when asked. */
  onOpen: (hit: SearchHit, moment: Moment, play: boolean) => void;
}

/** A quote from a recording: the words searched for marked, figures set heavier. */
export function Quote({ text }: { text: string }) {
  return (
    <>
      {quoteParts(text).map((p, i) => {
        const body = p.figure ? <strong key={i}>{p.text}</strong> : p.text;
        return p.hit ? <mark key={i}>{body}</mark> : <span key={i}>{body}</span>;
      })}
    </>
  );
}

function reasonOf(m: Moment): string | null {
  if (m.in_title && m.end_ms === 0) return strings.search.inTitle;
  if (m.by_meaning) return strings.search.byMeaning;
  if (m.near.length > 0) return strings.search.heardAs(m.near);
  return null;
}

interface CardProps {
  hit: SearchHit;
  memory: MemorySummary;
  selected: boolean;
  picked: boolean;
  tabbable: boolean;
  openAt: number | null;
  onPick: (id: string, how: PickHow) => void;
  onOpen: (hit: SearchHit, moment: Moment, play: boolean) => void;
}

const MomentCard = memo(function MomentCard({ hit, memory, selected, picked, tabbable, openAt, onPick, onOpen }: CardProps) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (selected) ref.current?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const titleOnly = hit.in_title && hit.end_ms === 0;
  const reason = reasonOf(hit);
  const facts = [hit.speaker, formatDay(memory.when), formatAgo(memory.when)].filter(Boolean).join(" · ");
  const open = (e: { metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }, moment: Moment, play: boolean) => {
    if (e.metaKey || e.ctrlKey) onPick(hit.id, "toggle");
    else if (e.shiftKey) onPick(hit.id, "range");
    else onOpen(hit, moment, play);
  };

  return (
    <div
      ref={ref}
      role="option"
      aria-selected={selected || picked}
      tabIndex={tabbable ? 0 : -1}
      className={["moment", selected ? "moment--selected" : "", picked ? "moment--picked" : ""].filter(Boolean).join(" ")}
      data-memory={hit.id}
      onClick={(e) => open(e, hit, false)}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) {
          e.preventDefault();
          onOpen(hit, hit, false);
        }
      }}
    >
      {titleOnly ? (
        <span className="moment__play moment__play--none" aria-hidden="true" />
      ) : (
        <button
          type="button"
          className="moment__play"
          aria-label={strings.search.playFrom(formatDuration(hit.start_ms))}
          title={strings.search.playFrom(formatDuration(hit.start_ms))}
          onClick={(e) => {
            e.stopPropagation();
            onOpen(hit, hit, true);
          }}
        >
          <PlayIcon />
        </button>
      )}
      <div className="moment__body">
        <div className="moment__facts">
          <span className="ellipsis">{facts}</span>
          {!titleOnly && <span className="moment__time mono">{formatDuration(hit.start_ms)}</span>}
        </div>
        <p className={`moment__quote${selected && openAt === hit.start_ms ? " moment__quote--open" : ""}`}>
          <Quote text={hit.snippet} />
        </p>
        {reason && <div className="moment__reason">{reason}</div>}
        {!titleOnly && (
          <div className="moment__from ellipsis" title={memory.title}>
            {strings.search.from(memory.title)}
          </div>
        )}
        {hit.more.length > 0 && (
          <div className="moment__more">
            <div className="moment__more-head">{strings.search.more(hit.more.length)}</div>
            {hit.more.map((m, i) => (
              <button
                key={i}
                type="button"
                className={`moment__other${selected && openAt === m.start_ms ? " moment__other--open" : ""}`}
                aria-label={strings.detail.seekTo(formatDuration(m.start_ms))}
                onClick={(e) => {
                  e.stopPropagation();
                  open(e, m, false);
                }}
              >
                <span className="mono moment__time">{formatDuration(m.start_ms)}</span>
                <span className="ellipsis">
                  <Quote text={m.snippet} />
                </span>
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
});

/** What a search found: one card per memory, opening on the moment that fits. */
export function Moments({ hits, memories, severalWords, selectedId, openAt, picked, onPick, onOpen }: Props) {
  const known = hits.filter((h) => memories.has(h.id));
  const groups = groupHits(known);
  const noneWithAll = severalWords && known.length > 0 && !known.some((h) => h.fit === "words" || h.fit === "near");
  const firstId = groups[0]?.hits[0]?.id;
  return (
    <div role="listbox" aria-multiselectable="true" aria-label={strings.search.results}>
      {noneWithAll && <div className="moments__note">{strings.search.noneWithAll}</div>}
      {groups.map((g) => (
        <section key={g.fit}>
          <div className="list__day">{strings.search.group[g.fit](severalWords)}</div>
          {g.hits.map((hit) => {
            const tabbable = hit.id === (selectedId ?? firstId);
            return (
              <MomentCard
                key={hit.id}
                hit={hit}
                memory={memories.get(hit.id)!}
                selected={hit.id === selectedId}
                picked={picked.has(hit.id)}
                tabbable={tabbable}
                openAt={hit.id === selectedId ? openAt : null}
                onPick={onPick}
                onOpen={onOpen}
              />
            );
          })}
        </section>
      ))}
    </div>
  );
}
