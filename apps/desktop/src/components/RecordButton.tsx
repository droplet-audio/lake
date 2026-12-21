import type { RecordingStatus } from "../api/types";
import { formatDuration } from "../lib/format";
import { strings } from "../strings";
import { MicIcon, StopIcon } from "./Icons";

/** Bars for the last few seconds of microphone level, newest at the right. */
export const WAVE_BARS = 40;

function LiveWave({ levels }: { levels: number[] }) {
  const w = 3;
  const gap = 1;
  const h = 18;
  const bars = levels.slice(-WAVE_BARS);
  const pad = WAVE_BARS - bars.length;
  return (
    <svg className="record__wave" width={WAVE_BARS * (w + gap)} height={h} aria-hidden="true">
      {bars.map((lv, i) => {
        // speech RMS sits around 0.02-0.2; a square root spreads it out
        const amp = Math.max(0.12, Math.min(1, Math.sqrt(lv) * 2.2));
        const bh = Math.max(2, Math.round(amp * h));
        return <rect key={i} x={(pad + i) * (w + gap)} y={(h - bh) / 2} width={w} height={bh} rx={1} />;
      })}
    </svg>
  );
}

/**
 * One control: Record when idle, then a live take (clock, waveform, Stop) while
 * recording. `compact` is the shut rail: the microphone alone, then Stop over the clock.
 */
export function RecordButton({
  recording,
  levels,
  busy,
  compact,
  onToggle,
  onPrime,
}: {
  recording: RecordingStatus;
  levels: number[];
  busy: boolean;
  compact?: boolean;
  onToggle: () => void;
  onPrime?: () => void;
}) {
  if (recording.state === "recording" || recording.state === "starting") {
    const starting = recording.state === "starting";
    return (
      <button
        type="button"
        className={`record record--on${starting ? " record--starting" : ""}${compact ? " record--compact" : ""}`}
        title={starting ? strings.topbar.cancelHint : strings.topbar.stopHint}
        aria-label={starting ? strings.topbar.starting : strings.topbar.stop}
        aria-pressed="true"
        disabled={busy}
        onClick={onToggle}
      >
        <span className="record__dot" aria-hidden="true" />
        <span className="record__time mono" aria-live="off">
          {formatDuration(starting ? 0 : recording.elapsed_ms)}
        </span>
        {!compact && <LiveWave levels={starting ? [] : levels} />}
        <span className="record__stop">
          <StopIcon />
        </span>
      </button>
    );
  }
  return (
    <button
      type="button"
      className="rail__item rail__item--record"
      title={strings.topbar.recordHint}
      aria-pressed="false"
      disabled={busy}
      onClick={onToggle}
      onMouseEnter={onPrime}
      onFocus={onPrime}
    >
      <MicIcon />
      <span className="rail__label">{strings.topbar.record}</span>
    </button>
  );
}
