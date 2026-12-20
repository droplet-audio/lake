import type { Status } from "../api/types";
import { formatPercent } from "../lib/format";
import { strings } from "../strings";

interface Props {
  status: Status;
  busy: boolean;
  onAction: (action: string) => void;
}

/** The product's single status indicator: Ready, Importing, or Needs attention with one action. */
export function StatusPill({ status, busy, onAction }: Props) {
  if (status.state === "working") {
    const percent = formatPercent(status.fraction);
    return (
      <div
        className="pill pill--working"
        role="status"
        aria-label={strings.a11y.statusPill}
        aria-busy="true"
      >
        <span className="pill__dot" aria-hidden="true" />
        <span className="pill__text">
          {strings.status.importing(status.queued, status.message || status.stage)}
        </span>
        <div className="pill__bar" aria-hidden="true">
          <div className="pill__fill" style={{ width: `${percent}%` }} />
        </div>
      </div>
    );
  }

  if (status.state === "attention") {
    const label =
      status.action === "download-model" ? strings.status.downloadModel
      : status.action === "retry-model" ? strings.status.retryModel
      : status.action === "download-router" ? strings.status.downloadRouter
      : null;
    return (
      <div className="pill pill--attention" role="status" aria-label={strings.a11y.statusPill}>
        <span className="pill__dot" aria-hidden="true" />
        <span className="pill__text" title={status.message}>
          {strings.status.attention(status.message)}
        </span>
        {label && status.action && (
          <button
            type="button"
            className="btn btn--quiet btn--small pill__action"
            disabled={busy}
            onClick={() => onAction(status.action!)}
          >
            {label}
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="pill" role="status" aria-label={strings.a11y.statusPill}>
      <span className="pill__dot" aria-hidden="true" />
      <span className="pill__text">{strings.status.ready}</span>
    </div>
  );
}
