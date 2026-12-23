import type { ModelProgressEvent } from "../api/types";

/** What Lake is doing with a model it is fetching. */
export type ModelStage = "starting" | "downloading" | "checking" | "unpacking";

/**
 * Where a running model download stands: the stage to name, and how full its
 * bar is. After the last byte Lake checks the file and unpacks it, which can
 * take tens of seconds; each of those steps counts from nothing to its end.
 */
export function modelStage(
  p: Pick<ModelProgressEvent, "done" | "total" | "step">,
): { stage: ModelStage; fraction: number } {
  if (!(p.total > 0)) return { stage: "starting", fraction: 0 };
  const fraction = Math.max(0, Math.min(1, p.done / p.total));
  if (p.step === "check") return { stage: "checking", fraction };
  if (p.step === "unpack") return { stage: "unpacking", fraction };
  return { stage: "downloading", fraction };
}
