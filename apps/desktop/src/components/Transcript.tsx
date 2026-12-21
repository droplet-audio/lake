import { memo } from "react";
import type { Segment, TimeRange, Transcript as TranscriptData } from "../api/types";
import { formatDuration } from "../lib/format";
import { strings } from "../strings";

interface Props {
  transcript: TranscriptData;
  currentMs: number;
  onSeek: (ms: number) => void;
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
}

const SegmentView = memo(function SegmentView({ segment, media, current, activeWord, onSeek }: SegmentProps) {
  const time = formatDuration(segment.start_ms);
  const wordClass = (i: number, startMs: number) =>
    `word${i === activeWord ? " word--active" : ""}${inMedia(media, startMs) ? " word--media" : ""}`;
  // Without word times the segment is judged by where it starts.
  const allMedia = segment.words.length === 0 && inMedia(media, segment.start_ms);
  return (
    <div className={`seg${current ? " seg--current" : ""}`}>
      <button
        type="button"
        className="seg__time mono"
        aria-label={strings.detail.seekTo(time)}
        onClick={() => onSeek(segment.start_ms)}
      >
        {time}
      </button>
      <div className="seg__body">
        <p className="seg__text">
          {segment.speaker && <span className="seg__speaker">{segment.speaker}</span>}
          {segment.words.length > 0
            ? segment.words.map((w, i) => (
                <span key={i}>
                  <span
                    className={wordClass(i, w.start_ms)}
                    title={inMedia(media, w.start_ms) ? strings.detail.mediaWords : undefined}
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

export function Transcript({ transcript, currentMs, onSeek, media = NO_MEDIA }: Props) {
  const active = locate(transcript, currentMs);
  return (
    <div className="transcript">
      {transcript.segments.map((seg, i) => (
        <SegmentView
          key={i}
          segment={seg}
          media={media}
          current={i === active.segment}
          activeWord={i === active.segment ? active.word : -1}
          onSeek={onSeek}
        />
      ))}
    </div>
  );
}
