import type { ModelProgressEvent, ModelSpec } from "../api/types";
import { formatMB, formatPercent } from "../lib/format";
import { strings } from "../strings";

interface Props {
  spec: ModelSpec | undefined;
  progress: ModelProgressEvent | null;
  busy: boolean;
  onDownload: () => void;
}

/** First-run card shown in the list pane while the speech model is missing. */
export function ModelCard({ spec, progress, busy, onDownload }: Props) {
  const downloading = !!progress && !progress.finished && !progress.error;
  const fraction = progress && progress.total > 0 ? progress.done / progress.total : 0;
  return (
    <div className="card" role="region" aria-label={strings.modelCard.title}>
      <div className="card__title">{strings.modelCard.title}</div>
      <p className="card__body">
        {spec ? strings.modelCard.body(spec.name, formatMB(spec.size)) : strings.modelCard.bodyUnknown}
      </p>
      {progress?.error && <p className="card__error">{strings.modelCard.failed(progress.error)}</p>}
      {progress?.finished && !progress.error ? (
        <p className="card__body">{strings.modelCard.finished}</p>
      ) : downloading ? (
        <>
          <div className="progress" aria-hidden="true">
            <div className="progress__fill" style={{ width: `${formatPercent(fraction)}%` }} />
          </div>
          <div className="card__row">
            <span className="muted mono">
              {progress.total > 0
                ? strings.modelCard.downloading(formatMB(progress.done), formatMB(progress.total))
                : strings.modelCard.starting}
            </span>
          </div>
        </>
      ) : (
        <div className="card__row">
          <span />
          <button type="button" className="btn btn--primary" disabled={busy} onClick={onDownload}>
            {strings.modelCard.button}
          </button>
        </div>
      )}
    </div>
  );
}
