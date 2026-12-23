import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const css = readFileSync(new URL("../src/app.css", import.meta.url), "utf8");
const rule = (selector) => css.match(new RegExp(`\\n${selector.replace(".", "\\.")} \\{([^}]*)\\}`))?.[1] ?? "";

test("the action pop-up keeps its title and Close in place while the list scrolls", () => {
  const head = rule(".picker__head");
  assert.match(head, /position: sticky/);
  assert.match(head, /top: 0/);
  // a see-through head would show the rows passing under it
  assert.match(head, /background: var\(--bg-raised\)/);
  // the pop-up's own top padding would let rows show above the head
  assert.match(rule(".picker"), /padding: 0 24px/);
});
