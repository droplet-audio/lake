import assert from "node:assert/strict";
import { test } from "node:test";
import { PAGE_PANELS, SETTINGS_PAGES, SETTINGS_PANELS, matchingPanels, pageOf, searchWords, textMatches } from "../src/lib/settingsNav.ts";

test("every panel is on one page, and no page is empty", () => {
  assert.equal(new Set(SETTINGS_PANELS).size, SETTINGS_PANELS.length);
  for (const page of SETTINGS_PAGES) {
    assert.ok(PAGE_PANELS[page].length > 0, page);
    for (const panel of PAGE_PANELS[page]) assert.equal(pageOf(panel), page);
  }
  // the panels Settings had before it was split into pages are all still somewhere
  assert.deepEqual(
    [...SETTINGS_PANELS].sort(),
    ["appearance", "connections", "export", "general", "labels", "library", "maintenance", "models", "search", "speakers", "updates"],
  );
});

test("a search is read word by word, whatever the case, accents or spacing", () => {
  assert.deepEqual(searchWords("  Empty   TRASH "), ["empty", "trash"]);
  assert.deepEqual(searchWords("   "), []);
  assert.ok(textMatches("Deleted memories in the trash. Empty now", "trash empty"));
  assert.ok(textMatches("Check for updates automatically", "updat auto"));
  assert.ok(textMatches("Café Röst", "cafe rost"));
  assert.ok(!textMatches("Check for updates automatically", "updates trash"));
  assert.ok(!textMatches("anything", ""));
});

test("a search shows the panels that say it, in page order, and only panels on screen", () => {
  const texts = {
    maintenance: "Maintenance Rebuild index 2 deleted memories in the trash Empty now",
    updates: "Updates Lake 0.4.2 Check now Channel Stable Beta",
    appearance: "Appearance Theme Match the system Light Dark",
    library: "Library Memories are stored in /Users/you/Lake Show in Finder",
  };
  assert.deepEqual(matchingPanels("trash", texts), ["maintenance"]);
  assert.deepEqual(matchingPanels("dark", texts), ["appearance"]);
  assert.deepEqual(matchingPanels("a", texts), ["appearance", "updates", "library", "maintenance"]);
  assert.deepEqual(matchingPanels("connections", texts), []);
  assert.deepEqual(matchingPanels("", texts), []);
});
