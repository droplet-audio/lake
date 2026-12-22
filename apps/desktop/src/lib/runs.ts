// The Rules page's "Rule runs": every time a rule acted, the latest first,
// under the day it happened.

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
