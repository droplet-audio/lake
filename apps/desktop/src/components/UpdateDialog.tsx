import { useEffect, useRef } from "react";
import { formatMB, formatPercent } from "../lib/format";
import { canClose, type UpdateOffer } from "../lib/updateOffer";
import { strings } from "../strings";
import { ImportIcon } from "./Icons";

interface Props {
  offer: UpdateOffer;
  onClose: () => void;
  /** Update, and Try again after a failed download. */
  onUpdate: () => void;
}

/**
 * The pop-up for a new version: Close or Update, then the download's progress,
 * then Lake restarts. What it shows at each step is decided in `lib/updateOffer`.
 */
export function UpdateDialog({ offer, onClose, onUpdate }: Props) {
  const s = strings.update.dialog;
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = dialog.current;
    if (!d) return;
    // a modal <dialog> keeps the keyboard inside it and the page behind it still
    d.showModal();
    // focus goes to the pop-up itself, not a button: a Return meant for a
    // field the person was typing in must not start an update
    d.focus({ preventScroll: true });
    return () => d.close();
  }, []);

  const closable = canClose(offer);
  let title: string;
  let body: React.ReactNode = null;
  switch (offer.step) {
    case "offer":
      title = s.title;
      body = offer.rollback ? s.bodyRollback(offer.version) : s.body(offer.version);
      break;
    case "downloading": {
      const pct = offer.total ? formatPercent(offer.done / offer.total) : null;
      title = s.downloading(offer.version);
      body = (
        <>
          <span
            className={`progress${pct === null ? " progress--unknown" : ""}`}
            role="progressbar"
            aria-label={strings.a11y.updateProgress}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={pct ?? undefined}
          >
            <span className="progress__fill" style={pct === null ? undefined : { width: `${pct}%` }} />
          </span>
          <span className="update-dialog__hint">
            {offer.total ? s.progress(formatMB(offer.done), formatMB(offer.total)) : s.starting}
          </span>
        </>
      );
      break;
    }
    case "waiting":
      title = s.downloaded(offer.version);
      body = offer.reason;
      break;
    case "restarting":
      title = s.restarting;
      body = s.restartingBody(offer.version);
      break;
    case "failed":
      title = s.failed;
      body = offer.message;
      break;
  }

  return (
    <dialog
      ref={dialog}
      className="update-dialog"
      tabIndex={-1}
      aria-labelledby="update-dialog-title"
      // Esc closes it only when Close would
      onCancel={(e) => {
        e.preventDefault();
        if (closable) onClose();
      }}
    >
      <h2 id="update-dialog-title" className="update-dialog__title">
        {title}
      </h2>
      <div className="update-dialog__body" aria-live="polite">
        {body}
      </div>
      <div className="update-dialog__actions">
        <button type="button" className="btn" disabled={!closable} onClick={onClose}>
          {s.close}
        </button>
        {(offer.step === "offer" || offer.step === "failed") && (
          <button type="button" className="btn btn--primary" onClick={onUpdate}>
            <ImportIcon />
            {offer.step === "failed" ? s.tryAgain : s.update}
          </button>
        )}
      </div>
    </dialog>
  );
}
