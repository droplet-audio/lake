import { useState } from "react";
import type { UpdateChannel, UpdateInfo } from "../api/types";
import { formatMB, formatPercent, formatRelative } from "../lib/format";
import { strings } from "../strings";
import { ImportIcon, RefreshIcon } from "./Icons";

interface Props {
  update: UpdateInfo;
  busyReason: string | null;
  onCheck: () => Promise<void>;
  onDownload: () => Promise<void>;
  onSetPrefs: (prefs: { auto?: boolean; channel?: UpdateChannel }) => Promise<void>;
  onRestart: () => void;
}

/** Settings > Updates: the version, the two choices, and what the updater is doing. */
export function UpdatesPanel({ update, busyReason, onCheck, onDownload, onSetPrefs, onRestart }: Props) {
  const s = strings.settings.updates;
  const [showNotes, setShowNotes] = useState(false);
  const phase = update.phase;
  const working = phase.state === "checking" || phase.state === "downloading" || phase.state === "installing";
  const host = update.feed_host ?? strings.update.theServer;

  let line: React.ReactNode = null;
  switch (phase.state) {
    case "checking":
      line = s.checking;
      break;
    case "up-to-date":
      line = s.upToDate;
      break;
    case "downloading": {
      const pct = phase.total ? formatPercent(phase.done / phase.total) : null;
      line = (
        <span className="update-progress">
          <span>
            {s.downloading(phase.version)}
            {phase.total ? ` ${formatMB(phase.done)} / ${formatMB(phase.total)}` : ""}
          </span>
          <span
            className="progress"
            role="progressbar"
            aria-label={strings.a11y.updateProgress}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={pct ?? undefined}
          >
            <span className="progress__fill" style={{ width: `${pct ?? 0}%` }} />
          </span>
        </span>
      );
      break;
    }
    case "available":
      line = phase.rollback ? s.availableRollback(phase.version) : s.available(phase.version);
      break;
    case "ready":
      line = phase.rollback ? s.readyRollback(phase.version) : s.ready(phase.version);
      break;
    case "installing":
      line = s.installing(phase.version);
      break;
    case "error":
      line = <span className="update-error">{phase.message}</span>;
      break;
  }

  return (
    <section className="panel" aria-label={s.title}>
      <h2 className="panel__title">{s.title}</h2>
      <div className="field">
        <div className="field__label">
          <span>{s.version(update.current)}</span>
          <span className="field__hint" aria-live="polite">
            {update.supported ? line : update.reason}
          </span>
          {update.supported && update.last_checked && phase.state !== "checking" && (
            <span className="field__hint">{s.lastChecked(formatRelative(update.last_checked))}</span>
          )}
        </div>
        <div className="field__control">
          {phase.state === "ready" ? (
            <span title={busyReason ?? undefined}>
              <button type="button" className="btn btn--primary btn--small" disabled={busyReason !== null} onClick={onRestart}>
                <RefreshIcon />
                {s.restart}
              </button>
            </span>
          ) : phase.state === "available" ? (
            <button type="button" className="btn btn--primary btn--small" onClick={() => void onDownload()}>
              <ImportIcon />
              {s.install}
            </button>
          ) : (
            <button
              type="button"
              className="btn btn--small"
              disabled={!update.supported || working}
              onClick={() => void onCheck()}
            >
              <RefreshIcon />
              {phase.state === "checking" ? s.checking : s.checkNow}
            </button>
          )}
        </div>
      </div>
      {(phase.state === "ready" || phase.state === "available") && phase.notes.trim() !== "" && (
        <div className="field field--stacked">
          <button
            type="button"
            className="btn btn--quiet btn--small update-notes__toggle"
            aria-expanded={showNotes}
            onClick={() => setShowNotes((v) => !v)}
          >
            {s.notes}
          </button>
          {showNotes && <ReleaseNotes text={phase.notes} />}
        </div>
      )}
      <label className="field">
        <span className="field__label">
          <span>{s.auto}</span>
          <span className="field__hint">{s.autoHint(host)}</span>
        </span>
        <input
          type="checkbox"
          className="switch"
          checked={update.auto === true}
          disabled={!update.supported}
          onChange={(e) => void onSetPrefs({ auto: e.target.checked })}
        />
      </label>
      <label className="field">
        <span className="field__label">
          <span>{s.channel}</span>
          <span className="field__hint">{s.channelHint}</span>
        </span>
        <select
          className="select"
          value={update.channel}
          disabled={!update.supported || phase.state === "installing"}
          onChange={(e) => void onSetPrefs({ channel: e.target.value as UpdateChannel })}
        >
          <option value="stable">{s.stable}</option>
          <option value="beta">{s.beta}</option>
        </select>
      </label>
    </section>
  );
}

/** Release notes are short Markdown from CHANGELOG.md: "- " lines become a list, the rest paragraphs. */
function ReleaseNotes({ text }: { text: string }) {
  const blocks: React.ReactNode[] = [];
  let items: string[] = [];
  const flush = () => {
    if (items.length) {
      blocks.push(
        <ul key={blocks.length}>
          {items.map((t, i) => (
            <li key={i}>{t}</li>
          ))}
        </ul>,
      );
      items = [];
    }
  };
  for (const raw of text.trim().split("\n")) {
    const line = raw.trim();
    const bullet = /^[-*]\s+(.*)$/.exec(line);
    if (bullet) {
      items.push(bullet[1].replace(/\*\*|__|`/g, ""));
      continue;
    }
    flush();
    if (line && !line.startsWith("#")) blocks.push(<p key={blocks.length}>{line.replace(/\*\*|__|`/g, "")}</p>);
  }
  flush();
  return <div className="update-notes">{blocks}</div>;
}
