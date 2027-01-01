import type { MemorySummary } from "../api/types.ts";
import { strings } from "../strings.ts";

type Clip = Pick<MemorySummary, "id" | "when" | "created_at" | "source_kind">;

/**
 * The Droplet clips in the list that came into the library since the list
 * was last read, in the list's order. A sync runs by itself when a Droplet
 * is plugged in, and a clip is filed under the day it was recorded, which
 * may be far down the list. The list holds the newest memories only, so one
 * that is new to the list but was imported long ago (it moved up when
 * another was deleted) has not arrived.
 */
export function arrived(before: Clip[], now: Clip[]): string[] {
  const known = new Set(before.map((m) => m.id));
  const newest = before.reduce((at, m) => (m.created_at > at ? m.created_at : at), "");
  return now.filter((m) => m.source_kind === "droplet" && !known.has(m.id) && m.created_at >= newest).map((m) => m.id);
}

/**
 * What the bar across the top says about the clips that came in, and the
 * memory its Show button opens: the newest of them. Null when none of them
 * is in the library any more.
 */
export function arrivalNotice(
  ids: string[],
  memories: ReadonlyMap<string, Pick<Clip, "id" | "when">>,
  dayKey: (iso: string) => string,
  dayLabel: (key: string) => string,
): { text: string; show: string } | null {
  const clips = ids.flatMap((id) => memories.get(id) ?? []).sort((a, b) => (a.when < b.when ? -1 : a.when > b.when ? 1 : 0));
  if (clips.length === 0) return null;
  const newest = clips[clips.length - 1];
  return {
    text: strings.notice.clipsArrived(clips.length, dayLabel(dayKey(clips[0].when)), dayLabel(dayKey(newest.when))),
    show: newest.id,
  };
}
