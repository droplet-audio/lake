import type { UpdateInfo } from "../api/types";

/** What the update pop-up shows, or null when there is nothing to show. */
export type UpdateOffer =
  /** A version is out: Close or Update. */
  | { step: "offer"; version: string; rollback: boolean }
  /** Update was pressed and the download is under way: Close is off. `total` is null until the size is known. */
  | { step: "downloading"; version: string; done: number; total: number | null }
  /** Downloaded, but Lake is in the middle of something: it restarts when that ends, and Close is back on. */
  | { step: "waiting"; version: string; reason: string }
  /** Lake is installing and about to reopen. */
  | { step: "restarting"; version: string }
  /** The download failed: Close or Try again. */
  | { step: "failed"; version: string; message: string };

export interface OfferInput {
  update: UpdateInfo | null;
  /** The version the person pressed Update for, or null. */
  accepted: string | null;
  /** True from a press on Update or Try again until the backend has answered it. */
  trying: boolean;
  /** The version the person closed the pop-up on; it is not offered again until Lake reopens. */
  dismissed: string | null;
  /** Settings shows updates itself, so the pop-up never opens over it. */
  onSettings: boolean;
  /** Why Lake can't restart right now (recording, importing), or null. */
  busyReason: string | null;
}

/**
 * The pop-up's whole behaviour, as one function of what the updater says and
 * what the person has pressed.
 *
 * Before Update is pressed it offers a version found by a check, but never
 * over Settings and never while Lake is busy (a pop-up would cover the button
 * that stops a recording). After Update is pressed it stays up until Lake
 * restarts, the download fails, or the offer goes away.
 */
export function updateOffer({ update, accepted, trying, dismissed, onSettings, busyReason }: OfferInput): UpdateOffer | null {
  if (!update || !update.supported) return null;
  const phase = update.phase;

  if (accepted === null) {
    if (onSettings || busyReason !== null) return null;
    if (phase.state !== "available" && phase.state !== "downloading" && phase.state !== "ready") return null;
    if (phase.version === dismissed) return null;
    return { step: "offer", version: phase.version, rollback: phase.state === "downloading" ? false : phase.rollback };
  }

  switch (phase.state) {
    case "downloading":
      return { step: "downloading", version: phase.version, done: phase.done, total: phase.total };
    case "available":
      // Update was pressed and the download has not reported yet
      return { step: "downloading", version: phase.version, done: 0, total: null };
    case "ready":
      return busyReason !== null
        ? { step: "waiting", version: phase.version, reason: busyReason }
        : { step: "restarting", version: phase.version };
    case "installing":
      return { step: "restarting", version: phase.version };
    case "error":
      return trying
        ? { step: "downloading", version: accepted, done: 0, total: null }
        : { step: "failed", version: accepted, message: phase.message };
    default:
      // the offer went away (a later check found nothing): so does the pop-up
      return trying ? { step: "downloading", version: accepted, done: 0, total: null } : null;
  }
}

/** True when the pop-up should ask the backend to install and reopen Lake now. */
export function shouldRestart(input: OfferInput): boolean {
  return input.update?.phase.state === "ready" && updateOffer(input)?.step === "restarting";
}

/** Close works except while the download runs and while Lake installs. */
export function canClose(offer: UpdateOffer): boolean {
  return offer.step !== "downloading" && offer.step !== "restarting";
}
