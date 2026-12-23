// What a search found, arranged for the list: which results go under which
// heading, how a quote is cut into plain and marked parts, and which words of
// an opened memory to mark.
import type { Moment, SearchHit } from "../api/types";

/** Why a result is in the list, strongest reason first. */
export type Fit = "words" | "near" | "some" | "meaning";

export function fitOf(m: Moment): Fit {
  // the same test, in the same order, as `Moment::fit` in lake-core, which orders the results
  if (m.by_meaning) return "meaning";
  if (m.near.length > 0) return "near";
  return m.all_words ? "words" : "some";
}

const ORDER: Fit[] = ["words", "near", "some", "meaning"];

/** The results under their headings, in the order the search gave within each. */
export function groupHits(hits: SearchHit[]): { fit: Fit; hits: SearchHit[] }[] {
  return ORDER.map((fit) => ({ fit, hits: hits.filter((h) => fitOf(h) === fit) })).filter((g) => g.hits.length > 0);
}

export interface QuotePart {
  text: string;
  /** A word of the search. */
  hit: boolean;
  /** A number, a price or a time: the kind of detail a search is usually after. */
  figure: boolean;
}

const FIGURE = /(?<![\p{L}\d.,:])([$€£]?\d[\d.,:]*\d|[$€£]?\d)(?:%|(?:st|nd|rd|th|k|am|pm)\b)?(?!\p{L})/giu;

function figures(text: string, hit: boolean): QuotePart[] {
  const out: QuotePart[] = [];
  let at = 0;
  for (const m of text.matchAll(FIGURE)) {
    if (m.index > at) out.push({ text: text.slice(at, m.index), hit, figure: false });
    out.push({ text: m[0], hit, figure: true });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at), hit, figure: false });
  return out;
}

/** Cuts a snippet, whose matches sit between `[` and `]`, into parts to draw. */
export function quoteParts(snippet: string): QuotePart[] {
  return snippet
    .split(/(\[[^\]]*\])/)
    .filter((p) => p !== "")
    .flatMap((p) => (p.startsWith("[") && p.endsWith("]") ? figures(p.slice(1, -1), true) : figures(p, false)));
}

/** A word as the search compares it: lower case, without the punctuation around it. */
export function plainWord(word: string): string {
  return word.toLowerCase().replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
}

/** The matched words of a snippet, to mark the same words where the memory is opened. */
export function hitWords(snippet: string): Set<string> {
  const out = new Set<string>();
  for (const m of snippet.matchAll(/\[([^\]]*)\]/g)) {
    for (const w of m[1].split(/\s+/)) {
      const p = plainWord(w);
      if (p) out.add(p);
    }
  }
  return out;
}

/** What Lake keeps of a search, when the person lets it (docs/UI-API.md, `note_search`). */
export interface ShownResult {
  id: string;
  start_ms: number;
  end_ms: number;
  in_title?: true;
}

export interface OpenedResult {
  /** When it was opened, RFC 3339 UTC. */
  at: string;
  id: string;
  start_ms: number;
  end_ms: number;
  /** Where the memory stood on the screen, from 0, top to bottom. */
  rank: number;
  /** 0 for the result's best moment, 1.. for one of its other moments. */
  moment: number;
  /** Audio played while it was open. */
  played: boolean;
}

/** The results in the order the screen lists them: heading by heading, top to bottom. */
export function screenOrder(hits: SearchHit[]): SearchHit[] {
  return groupHits(hits).flatMap((g) => g.hits);
}

/** The first results on the screen, as the history names them. */
export function shownOf(ordered: SearchHit[]): ShownResult[] {
  return ordered.slice(0, 10).map((h) => ({ id: h.id, start_ms: h.start_ms, end_ms: h.end_ms, ...(h.in_title && h.end_ms === 0 ? { in_title: true as const } : {}) }));
}

/** A result that was opened, as the history names it; `null` when the search does not list that memory. */
export function openedOf(ordered: SearchHit[], id: string, at: { start_ms: number; end_ms: number }, played: boolean, when: string): OpenedResult | null {
  const rank = ordered.findIndex((h) => h.id === id);
  if (rank < 0) return null;
  const hit = ordered[rank];
  const moment = hit.start_ms === at.start_ms ? 0 : hit.more.findIndex((m) => m.start_ms === at.start_ms) + 1;
  return { at: when, id, start_ms: at.start_ms, end_ms: at.end_ms, rank, moment, played };
}

/** Now, as the history writes a time: RFC 3339, UTC, to the second. */
export function stamp(now: Date = new Date()): string {
  return `${now.toISOString().slice(0, 19)}Z`;
}

/** Where an opened memory should land, and what to mark there. */
export interface Landing {
  start_ms: number;
  end_ms: number;
  words: ReadonlySet<string>;
  /** Every moment of the memory that fits, for the ticks on the waveform. */
  ticks: number[];
  /** Start playing on arrival. */
  play: boolean;
  /** Changes with every click, so the same moment can be opened twice. */
  turn: number;
}

/** The landing for one moment of a hit. A match in the title has no place in the recording. */
export function landingOf(hit: SearchHit, moment: Moment, play: boolean, turn: number): Landing | null {
  if (moment.in_title && moment.end_ms === 0) return null;
  const all = [hit as Moment, ...hit.more].filter((m) => !(m.in_title && m.end_ms === 0));
  return {
    start_ms: moment.start_ms,
    end_ms: moment.end_ms,
    words: hitWords(moment.snippet),
    ticks: all.map((m) => m.start_ms),
    play,
    turn,
  };
}

/** True when a segment of the transcript overlaps the moment. */
export function inMoment(seg: { start_ms: number; end_ms: number }, landing: { start_ms: number; end_ms: number }): boolean {
  return seg.start_ms < landing.end_ms && seg.end_ms > landing.start_ms;
}
