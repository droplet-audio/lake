// Appearance: follow the system, or force light or dark. A per-machine UI
// preference, kept in localStorage (the library's lake.toml is about memories).
export type Theme = "system" | "light" | "dark";

const KEY = "lake.theme";

export function loadTheme(): Theme {
  try {
    const v = localStorage.getItem(KEY);
    if (v === "light" || v === "dark" || v === "system") return v;
  } catch {
    // storage may be unavailable; the system setting applies
  }
  return "system";
}

export function applyTheme(theme: Theme): void {
  const root = document.documentElement;
  if (theme === "system") delete root.dataset.theme;
  else root.dataset.theme = theme;
  try {
    if (theme === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, theme);
  } catch {
    // fine: the choice lasts for this session
  }
}
