// The Rules page's "Rule runs": every time a rule acted, the latest first,
// under the day it happened.

import { strings } from "../strings.ts";

interface Run {
  at: string;
  undone: boolean;
}

export interface RunDay<T> {
  day: string;
  runs: T[];
}

/**
 * Runs in order, the latest first, grouped by local day. A run that was taken
 * back is gone, not struck through.
 */
export function runsByDay<T extends Run>(activity: T[], dayKey: (iso: string) => string): RunDay<T>[] {
  const runs = activity.filter((a) => !a.undone).sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
  const days: RunDay<T>[] = [];
  for (const run of runs) {
    const day = dayKey(run.at);
    const last = days[days.length - 1];
    if (last && last.day === day) last.runs.push(run);
    else days.push({ day, runs: [run] });
  }
  return days;
}

interface DidStep {
  action: string;
  ok: boolean;
  note: string;
  state?: string;
}

/** The services whose Ask step runs in the background, by the start of the action's name. */
const WORKERS: [string, string][] = [
  ["anthropic.", "Claude"],
  ["openai.", "ChatGPT"],
];

/**
 * One step of a run as a line for a person. A step that is still running in
 * the background, waiting for a yes or turned down has not failed, though the
 * engine records it as not done.
 */
export function didLine(d: DidStep): { text: string; failed: boolean } {
  const t = strings.steps;
  if (d.state === "waiting") return { text: t.stateWaiting, failed: false };
  if (d.state === "declined") return { text: t.stateDeclined, failed: false };
  if (d.state === "queued") {
    const who = WORKERS.find(([start]) => d.action.startsWith(start));
    return { text: who ? t.stateWorking(who[1]) : t.stateQueued, failed: false };
  }
  if (d.ok) return { text: d.note.charAt(0).toUpperCase() + d.note.slice(1), failed: false };
  return { text: strings.today.couldNot(d.note), failed: true };
}
