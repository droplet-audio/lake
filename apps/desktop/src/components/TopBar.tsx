import type { RefObject } from "react";
import type { RecordingStatus, Status, UpdateInfo } from "../api/types";
import { formatDuration } from "../lib/format";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";
import { CloseIcon, ImportIcon, MicIcon, SearchIcon, StopIcon } from "./Icons";
import { StatusPill } from "./StatusPill";
import { UpdateChip } from "./UpdateChip";

interface Props {
  status: Status;
  actionBusy: boolean;
  onStatusAction: (action: string) => void;
  recording: RecordingStatus;
  recordLevels: number[];
  recordBusy: boolean;
  onToggleRecord: () => void;
  onPrimeRecord: () => void;
  onImport: () => void;
  query: string;
  onQueryChange: (q: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  platform: Platform;
  update: UpdateInfo | null;
  updateBusyReason: string | null;
  onUpdateRestart: () => void;
}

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

/** One control: Record when idle, then a live take (clock, waveform, Stop) while recording. */
export function RecordButton({
  recording,
  levels,
  busy,
  onToggle,
  onPrime,
}: {
  recording: RecordingStatus;
  levels: number[];
  busy: boolean;
  onToggle: () => void;
  onPrime?: () => void;
}) {
  if (recording.state === "recording" || recording.state === "starting") {
    const starting = recording.state === "starting";
    return (
      <button
        type="button"
        className={`record record--on${starting ? " record--starting" : ""}`}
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
        <LiveWave levels={starting ? [] : levels} />
        <span className="record__stop">
          <StopIcon />
        </span>
      </button>
    );
  }
  return (
    <button
      type="button"
      className="topbtn topbtn--record"
      title={strings.topbar.recordHint}
      aria-pressed="false"
      disabled={busy}
      onClick={onToggle}
      onMouseEnter={onPrime}
      onFocus={onPrime}
    >
      <MicIcon />
      <span className="topbtn__label">{strings.topbar.record}</span>
    </button>
  );
}

export function TopBar({
  status,
  actionBusy,
  onStatusAction,
  recording,
  recordLevels,
  recordBusy,
  onToggleRecord,
  onPrimeRecord,
  onImport,
  query,
  onQueryChange,
  searchRef,
  platform,
  update,
  updateBusyReason,
  onUpdateRestart,
}: Props) {
  return (
    <header className="topbar">
      <div className="topbar__brand">
        <span className="wordmark">{strings.appName}</span>
      </div>
      <div className="search">
        <SearchIcon />
        <input
          ref={searchRef}
          className="input search__input"
          type="search"
          value={query}
          placeholder={strings.topbar.searchPlaceholder}
          aria-label={strings.topbar.searchLabel}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              onQueryChange("");
              e.currentTarget.blur();
            }
          }}
        />
        {query ? (
          <button
            type="button"
            className="search__clear"
            aria-label={strings.topbar.clearSearch}
            onClick={() => {
              onQueryChange("");
              searchRef.current?.focus();
            }}
          >
            <CloseIcon />
          </button>
        ) : (
          <span className="search__hint" aria-hidden="true">
            {platform === "macos" ? strings.topbar.shortcutMac : strings.topbar.shortcutOther}
          </span>
        )}
      </div>
      <div className="topbar__right">
        <div className="topbar__status">
          <StatusPill status={status} busy={actionBusy} onAction={onStatusAction} />
          <UpdateChip update={update} busyReason={updateBusyReason} onRestart={onUpdateRestart} />
        </div>
        <RecordButton
          recording={recording}
          levels={recordLevels}
          busy={recordBusy}
          onToggle={onToggleRecord}
          onPrime={onPrimeRecord}
        />
        <button type="button" className="topbtn" title={strings.topbar.importHint} onClick={onImport}>
          <ImportIcon />
          <span className="topbtn__label">{strings.topbar.importLabel}</span>
        </button>
      </div>
    </header>
  );
}
