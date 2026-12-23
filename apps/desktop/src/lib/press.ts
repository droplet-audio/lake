// The button press that made a Droplet clip: where it falls in the recording,
// what the clip kept around it, and where its mark goes in the transcript.
import type { Memory, Transcript } from "../api/types";

/** Under this much after the press, the clip is a look-back save: it ends as the double click does. */
const WENT_ON_MS = 2000;

/** Where the button was pressed, in ms from the start; null for a file, a clip no press made, or a stamp past the end. */
export function pressOf(memory: Pick<Memory, "source" | "duration_ms">): number | null {
  const ms = memory.source.press_ms;
  if (ms === undefined || ms === null || ms < 0) return null;
  if (memory.duration_ms > 0 && ms > memory.duration_ms) return null;
  return ms;
}

export interface Kept {
  /** How much the Droplet kept from before the press; 0 when it kept nothing. */
  before_ms: number;
  /** How long it went on recording after the press; 0 for a look-back save. */
  after_ms: number;
}

export function keptOf(pressMs: number, durationMs: number): Kept {
  const after = Math.max(0, durationMs - pressMs);
  return { before_ms: pressMs, after_ms: after < WENT_ON_MS ? 0 : after };
}

/** A length as it is said: "30 s", "2 min 10 s", "1 h 5 min". */
export function lengthText(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return s % 60 === 0 ? `${m} min` : `${m} min ${s % 60} s`;
  return m % 60 === 0 ? `${Math.floor(m / 60)} h` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

export interface PressPlace {
  /** The segment the mark is drawn in. */
  segment: number;
  /** The mark goes before this word; past the last word (or 1 where a segment has no words) it goes after the text. */
  word: number;
}

/** Before the first word said at or after the press; after the last word when everything was said before it. */
export function pressPlace(transcript: Transcript | null, pressMs: number | null): PressPlace | null {
  const segs = transcript?.segments ?? [];
  if (pressMs === null || segs.length === 0) return null;
  for (let s = 0; s < segs.length; s++) {
    const seg = segs[s];
    if (seg.words.length === 0) {
      if (seg.start_ms >= pressMs) return { segment: s, word: 0 };
      continue;
    }
    const w = seg.words.findIndex((x) => x.start_ms >= pressMs);
    if (w >= 0) return { segment: s, word: w };
  }
  const last = segs[segs.length - 1];
  return { segment: segs.length - 1, word: Math.max(1, last.words.length) };
}
