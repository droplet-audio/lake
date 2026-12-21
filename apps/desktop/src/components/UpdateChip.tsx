import type { UpdateInfo } from "../api/types";
import { strings } from "../strings";

interface Props {
  update: UpdateInfo | null;
  /** Why Lake can't restart right now (recording, importing), or null. */
  busyReason: string | null;
  onRestart: () => void;
}

/**
 * Appears beside the status pill only once an update is downloaded and
 * verified. Lake never restarts by itself: the update installs on quit, or
 * here with one click when Lake is idle.
 */
export function UpdateChip({ update, busyReason, onRestart }: Props) {
  const phase = update?.phase;
  if (!phase) return null;
  if (phase.state === "installing") {
    return (
      <span className="update-chip update-chip--installing" role="status">
        {strings.update.installing}
      </span>
    );
  }
  if (phase.state !== "ready") return null;
  const hint = busyReason ?? strings.update.chipTitle(phase.version);
  // a disabled button shows no tooltip in every web view, so the hint sits on a wrapper
  return (
    <span className="update-chip__wrap" title={hint}>
      <button type="button" className="update-chip" disabled={busyReason !== null} onClick={onRestart}>
        <span className="update-chip__dot" aria-hidden="true" />
        {strings.update.chip}
      </button>
    </span>
  );
}
