// Picks the real backend inside Tauri and the browser mock everywhere else,
// so `pnpm dev` works in a plain browser.
import type { LakeApi } from "./types";

export const isTauri = "__TAURI_INTERNALS__" in window;

async function load(): Promise<LakeApi> {
  if (isTauri) {
    const m = await import("./tauri");
    return m.tauriApi;
  }
  const m = await import("./mock");
  return m.createMockApi();
}

/** Resolved once at startup; `App` awaits it before rendering anything. */
export const apiReady: Promise<LakeApi> = load();

export type * from "./types";
