import type { RefObject } from "react";
import type { RecordingStatus, Status } from "../api/types";
import { formatDuration } from "../lib/format";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";
import { CloseIcon, ImportIcon, MicIcon, SearchIcon, StopIcon } from "./Icons";
import { StatusPill } from "./StatusPill";

interface Props {
  status: Status;
  actionBusy: boolean;
  onStatusAction: (action: string) => void;
  recording: RecordingStatus;
  recordBusy: boolean;
  onToggleRecord: () => void;
  onImport: () => void;
  query: string;
  onQueryChange: (q: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  platform: Platform;
}

/** One control that is a Record button when idle and a live take (clock, level, Stop) while recording. */
export function RecordButton({
  recording,
  busy,
  onToggle,
}: {
  recording: RecordingStatus;
  busy: boolean;
  onToggle: () => void;
}) {
  if (recording.state === "recording") {
    const level = Math.min(1, Math.sqrt(recording.level) * 1.6);
    return (
      <button
        type="button"
        className="record record--on"
        title={strings.topbar.stopHint}
        aria-label={strings.topbar.stop}
        aria-pressed="true"
        disabled={busy}
        onClick={onToggle}
      >
        <span className="record__dot" aria-hidden="true" />
        <span className="record__time mono" aria-live="off">
          {formatDuration(recording.elapsed_ms)}
        </span>
        <span className="record__meter" aria-hidden="true">
          <span className="record__meter-fill" style={{ width: `${Math.round(level * 100)}%` }} />
        </span>
        <span className="record__stop">
          <StopIcon />
        </span>
      </button>
    );
  }
  return (
    <button
      type="button"
      className="iconbtn iconbtn--record"
      title={strings.topbar.recordHint}
      aria-label={strings.topbar.record}
      aria-pressed="false"
      disabled={busy}
      onClick={onToggle}
    >
      <MicIcon />
    </button>
  );
}

export function TopBar({
  status,
  actionBusy,
  onStatusAction,
  recording,
  recordBusy,
  onToggleRecord,
  onImport,
  query,
  onQueryChange,
  searchRef,
  platform,
}: Props) {
  return (
    <header className="topbar">
      <div className="topbar__status">
        <StatusPill status={status} busy={actionBusy} onAction={onStatusAction} />
      </div>
      <div className="topbar__right">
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
        <RecordButton recording={recording} busy={recordBusy} onToggle={onToggleRecord} />
        <button
          type="button"
          className="iconbtn"
          title={strings.topbar.importHint}
          aria-label={strings.topbar.importButton}
          onClick={onImport}
        >
          <ImportIcon />
        </button>
      </div>
    </header>
  );
}
