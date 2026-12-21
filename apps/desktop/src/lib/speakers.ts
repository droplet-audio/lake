import type { SpeakerInfo } from "../api/types";

/** Six hues that read on light and dark (tokens.css --spk-1..6); the wearer is the accent colour. */
export const SPEAKER_HUES = 6;

/** The colour slot of each speaker: "me", or 1..6 in order of first speech. */
export function speakerColors(speakers: SpeakerInfo[]): Map<string, string> {
  const out = new Map<string, string>();
  let n = 0;
  for (const s of speakers) {
    if (s.me) out.set(s.id, "var(--accent)");
    else out.set(s.id, `var(--spk-${(n++ % SPEAKER_HUES) + 1})`);
  }
  return out;
}

/** The people worth suggesting when naming a speaker, best first: names already in this memory are left out. */
export function suggestions<T extends { name: string; me: boolean }>(voices: T[], taken: string[], query: string): T[] {
  const q = query.trim().toLowerCase();
  return voices
    .filter((v) => !taken.includes(v.me ? "Me" : v.name))
    .filter((v) => !q || (v.me ? "me" : v.name.toLowerCase()).includes(q))
    .sort((a, b) => Number(b.me) - Number(a.me) || a.name.localeCompare(b.name))
    .slice(0, 6);
}
