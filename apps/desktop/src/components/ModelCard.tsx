import type { ModelProgressEvent, ModelSpec } from "../api/types";
import { formatMB, formatPercent } from "../lib/format";
import { modelStage } from "../lib/modelProgress";
import { strings } from "../strings";
import { ImportIcon } from "./Icons";

interface Props {
  spec: ModelSpec | undefined;
  /** The sorting model, when it is not installed yet: it downloads right after. */
  routerSpec?: ModelSpec;
  progress: ModelProgressEvent | null;
  busy: boolean;
  onDownload: () => void;
}

/**
 * First-run card shown in the list pane while the models are missing: one click
 * downloads the speech model, then the sorting model.
 */
export function ModelCard({ spec, routerSpec, progress, busy, onDownload }: Props) {
  const downloading = !!progress && !progress.finished && !progress.error;
  const { stage, fraction } = modelStage(progress ?? { done: 0, total: 0 });
  const sorting = !!routerSpec && progress?.id === routerSpec.id;
  const title = sorting ? strings.modelCard.routerTitle : strings.modelCard.title;
  return (
    <div className="card" role="region" aria-label={title}>
      <div className="card__title">{title}</div>
      <p className="card__body">
        {sorting
          ? strings.modelCard.routerBody(formatMB(routerSpec.size))
          : spec ? strings.modelCard.body(spec.name, formatMB(spec.size)) : strings.modelCard.bodyUnknown}
        {!sorting && routerSpec && ` ${strings.modelCard.thenRouter(formatMB(routerSpec.size))}`}
      </p>
      {progress?.error && <p className="card__error">{strings.modelCard.failed(progress.error)}</p>}
      {progress?.finished && !progress.error && !(routerSpec && progress.id !== routerSpec.id) ? (
        <p className="card__body">{strings.modelCard.finished}</p>
      ) : downloading ? (
        <>
          <div className="progress" aria-hidden="true">
            {/* keyed by the step, so a new step starts empty instead of sliding back from full */}
            <div key={stage} className="progress__fill" style={{ width: `${formatPercent(fraction)}%` }} />
          </div>
          <div className="card__row">
            <span className="muted mono">
              {stage === "starting" ? strings.modelCard.starting
                : stage === "checking" ? strings.modelCard.checking(formatPercent(fraction))
                : stage === "unpacking" ? strings.modelCard.unpacking(formatPercent(fraction))
                : strings.modelCard.downloading(formatMB(progress.done), formatMB(progress.total))}
            </span>
          </div>
        </>
      ) : (
        <div className="card__row">
          <span />
          <button type="button" className="btn btn--primary" disabled={busy} onClick={onDownload}>
            <ImportIcon />
            {strings.modelCard.button}
          </button>
        </div>
      )}
    </div>
  );
}
