// Settings is a handful of pages picked from a list, each holding a few panels, and a search
// box that looks through every panel at once.

/** The pages, in the order the list shows them. */
export const SETTINGS_PAGES = ["general", "library", "labels", "speakers", "models", "export", "connections"] as const;
export type SettingsPage = (typeof SETTINGS_PAGES)[number];

/** The panels on each page, top to bottom. A panel is on one page only. */
export const PAGE_PANELS = {
  general: ["general", "appearance", "updates"],
  library: ["library", "search", "maintenance"],
  labels: ["labels"],
  speakers: ["speakers"],
  models: ["models"],
  export: ["export"],
  connections: ["connections"],
} as const satisfies Record<SettingsPage, readonly string[]>;

export type SettingsPanel = (typeof PAGE_PANELS)[SettingsPage][number];

/** Every panel, in the order a search lists them. */
export const SETTINGS_PANELS: readonly SettingsPanel[] = SETTINGS_PAGES.flatMap((p) => PAGE_PANELS[p]);

export function pageOf(panel: SettingsPanel): SettingsPage {
  return SETTINGS_PAGES.find((p) => (PAGE_PANELS[p] as readonly string[]).includes(panel)) ?? "general";
}

/** Lower case, accents dropped, runs of spaces as one: "Café  Röst" reads "cafe rost". */
function plain(text: string): string {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/\s+/g, " ")
    .trim();
}

/** The words of a search; none when the box holds only spaces. */
export function searchWords(query: string): string[] {
  const q = plain(query);
  return q ? q.split(" ") : [];
}

/** Whether a piece of the page says every word of the search, in any order, as a word or part of one. */
export function textMatches(text: string, query: string): boolean {
  const words = searchWords(query);
  if (words.length === 0) return false;
  const hay = plain(text);
  return words.every((w) => hay.includes(w));
}

/**
 * The panels a search shows, in page order, given what each panel on screen says.
 * A panel that is not there (no connections in this build, say) is not in `texts`.
 */
export function matchingPanels(query: string, texts: Partial<Record<SettingsPanel, string>>): SettingsPanel[] {
  return SETTINGS_PANELS.filter((p) => {
    const text = texts[p];
    return text !== undefined && textMatches(text, query);
  });
}
