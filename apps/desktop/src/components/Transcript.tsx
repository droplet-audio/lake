import { memo } from "react";
import type { Segment, Transcript as TranscriptData } from "../api/types";
import { formatDuration } from "../lib/format";
import { strings } from "../strings";

interface Props {
  transcript: TranscriptData;
  currentMs: number;
  onSeek: (ms: number) => void;
}

interface SegmentProps {
  segment: Segment;
  current: boolean;
  activeWord: number;
  onSeek: (ms: number) => void;
}

const SegmentView = memo(function SegmentView({ segment, current, activeWord, onSeek }: SegmentProps) {
  const time = formatDuration(segment.start_ms);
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
                  <span className={`word${i === activeWord ? " word--active" : ""}`}>{w.text}</span>{" "}
                </span>
              ))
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

export function Transcript({ transcript, currentMs, onSeek }: Props) {
  const active = locate(transcript, currentMs);
  return (
    <div className="transcript">
      {transcript.segments.map((seg, i) => (
        <SegmentView
          key={i}
          segment={seg}
          current={i === active.segment}
          activeWord={i === active.segment ? active.word : -1}
          onSeek={onSeek}
        />
      ))}
    </div>
  );
}
