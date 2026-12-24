import { strings } from "../strings.ts";

/**
 * What Lake says in the bar across the top once a recording stops. A take
 * that was kept says nothing there: the status at the top right already shows
 * Lake working on it. One too short to keep is said, since nothing else shows it.
 */
export function noticeAfterRecording(kept: boolean): string | null {
  return kept ? null : strings.notice.recordingTooShort;
}
