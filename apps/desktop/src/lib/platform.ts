export type Platform = "macos" | "windows" | "linux";

/** Coarse platform detection, used only for small presentation differences. */
export function detectPlatform(): Platform {
  const p = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
  if (/Mac|iPhone|iPad/i.test(p)) return "macos";
  if (/Win/i.test(p)) return "windows";
  return "linux";
}

export function currentPlatform(): Platform {
  const p = document.documentElement.dataset.platform;
  return p === "macos" || p === "windows" || p === "linux" ? p : detectPlatform();
}
