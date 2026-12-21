import { memo } from "react";
import type { Segment, SpeakerInfo, TimeRange, Transcript as TranscriptData } from "../api/types";
import { formatDuration } from "../lib/format";
import { strings } from "../strings";

interface Props {
  transcript: TranscriptData;
  currentMs: number;
  onSeek: (ms: number) => void;
  /** Speakers of this memory (empty: no labels yet). */
  speakers?: SpeakerInfo[];
  colors?: Map<string, string>;
  onSpeaker?: (speaker: SpeakerInfo, anchor: HTMLElement) => void;
  /** Parts Lake heard as TV, radio or a podcast; their words are shown dimmed. */
  media?: TimeRange[];
}

const NO_MEDIA: TimeRange[] = [];

function inMedia(media: TimeRange[], ms: number): boolean {
  return media.some((r) => ms >= r.start_ms && ms < r.end_ms);
}

interface SegmentProps {
  segment: Segment;
  media: TimeRange[];
  current: boolean;
  activeWord: number;
  onSeek: (ms: number) => void;
  /** Set on the first segment of a speaker's turn. */
  speaker: SpeakerInfo | null;
  /** A label with no SpeakerInfo (older transcripts). */
  plainSpeaker: string | null;
  color: string | undefined;
  onSpeaker?: (speaker: SpeakerInfo, anchor: HTMLElement) => void;
}

const SegmentView = memo(function SegmentView({
  segment,
  media,
  current,
  activeWord,
  onSeek,
  speaker,
  plainSpeaker,
  color,
  onSpeaker,
}: SegmentProps) {
  const time = formatDuration(segment.start_ms);
  const turn = speaker !== null || plainSpeaker !== null;
  const wordClass = (i: number, startMs: number) =>
    `word${i === activeWord ? " word--active" : ""}${inMedia(media, startMs) ? " word--media" : ""}`;
  // Without word times the segment is judged by where it starts.
  const allMedia = segment.words.length === 0 && inMedia(media, segment.start_ms);
  return (
    <div
      className={`seg${current ? " seg--current" : ""}${turn ? " seg--turn" : ""}`}
      style={color ? ({ "--speaker": color } as React.CSSProperties) : undefined}
    >
      <button
        type="button"
        className="seg__time mono"
        aria-label={strings.detail.seekTo(time)}
        onClick={() => onSeek(segment.start_ms)}
      >
        {time}
      </button>
      <div className="seg__body">
        {speaker ? (
          <button
            type="button"
            className={`seg__speaker${speaker.me ? " seg__speaker--me" : ""}`}
            aria-haspopup="dialog"
            title={strings.speakers.why(speaker)}
            onClick={(e) => onSpeaker?.(speaker, e.currentTarget)}
          >
            {speaker.label}
          </button>
        ) : (
          plainSpeaker && <span className="seg__speaker">{plainSpeaker}</span>
        )}
        <p className="seg__text">
          {segment.words.length > 0
            ? segment.words.map((w, i) => (
                <span key={i}>
                  <span
                    className={wordClass(i, w.start_ms)}
                    title={inMedia(media, w.start_ms) ? strings.detail.mediaWords : undefined}
                    onClick={() => {
                      // dragging over words selects them; only a plain click plays from the word
                      if (!window.getSelection()?.toString()) onSeek(w.start_ms);
                    }}
                  >
                    {w.text}
                  </span>{" "}
                </span>
              ))
            : allMedia
              ? <span className="word--media" title={strings.detail.mediaWords}>{segment.text}</span>
              : segment.text}
        </p>
      </div>
    </div>
  );
});

function locate(transcript: TranscriptData, ms: number): { segment: number; word: number } {
  const segs = transcript.segments;
  for (let s = 0; s < segs.length; s++) {
    const seg = segs[s];
    const next = segs[s + 1];
    // A segment stays current until the next one starts, so gaps keep the last word lit.
    if (ms >= seg.start_ms && (next ? ms < next.start_ms : ms <= seg.end_ms + 2000)) {
      let word = -1;
      for (let w = 0; w < seg.words.length; w++) {
        if (seg.words[w].start_ms <= ms) word = w;
        else break;
      }
      return { segment: s, word };
    }
  }
  return { segment: -1, word: -1 };
}

/** True where a segment's speaker differs from the last labelled segment before it. */
function turnStarts(segments: Segment[]): boolean[] {
  const out: boolean[] = [];
  let prev: string | null = null;
  for (const seg of segments) {
    const k = seg.speaker_id ?? seg.speaker ?? null;
    out.push(k !== null && k !== prev);
    if (k !== null) prev = k;
  }
  return out;
}

/** The transcript as a conversation: a speaker's name opens each of their turns. */
export function Transcript({
  transcript,
  currentMs,
  onSeek,
  speakers = [],
  colors,
  onSpeaker,
  media = NO_MEDIA,
}: Props) {
  const active = locate(transcript, currentMs);
  const byId = new Map(speakers.map((s) => [s.id, s]));
  const opensTurn = turnStarts(transcript.segments);
  return (
    <div className="transcript">
      {transcript.segments.map((seg, i) => {
        const opens = opensTurn[i];
        const info = seg.speaker_id ? (byId.get(seg.speaker_id) ?? null) : null;
        return (
          <SegmentView
            key={i}
            segment={seg}
            media={media}
            current={i === active.segment}
            activeWord={i === active.segment ? active.word : -1}
            onSeek={onSeek}
            speaker={opens && info ? info : null}
            plainSpeaker={opens && !info ? seg.speaker : null}
            color={info ? colors?.get(info.id) : undefined}
            onSpeaker={onSpeaker}
          />
        );
      })}
    </div>
  );
}
