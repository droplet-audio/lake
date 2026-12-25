import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const css = readFileSync(new URL("../src/app.css", import.meta.url), "utf8");
const rule = (selector) => {
  const at = css.indexOf(`\n${selector} {`);
  assert.notEqual(at, -1, `${selector} is in app.css`);
  return css.slice(at, css.indexOf("}", at));
};

// A grid column left to size itself grows to fit the longest line inside it,
// so one long status message (a damaged file's whole path) made the app wider
// than its window and pushed every page off the right edge.
test("the app's one column is held to the window's width", () => {
  assert.match(rule(".app"), /grid-template-columns:\s*minmax\(0,\s*1fr\)/);
});

test("the status message in the header has a width limit", () => {
  assert.match(rule(".statusbar .pill"), /max-width:\s*\d+px/);
  assert.match(rule(".statusbar .pill"), /min-width:\s*0/);
});
