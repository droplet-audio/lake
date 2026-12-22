import assert from "node:assert/strict";
import { test } from "node:test";
import { blocks, spans } from "../src/lib/markdown.ts";

test("a report reads as headings, lists and paragraphs", () => {
  const b = blocks("# Powder skis\n\nPick the **Maverick**:\nit is cheapest.\n\n- Maverick, $449.99\n- Sender, $499\n\n1. Buy\n2. Ski\n\n#### Deep heading");
  assert.deepEqual(
    b.map((x) => x.kind),
    ["heading", "paragraph", "list", "list", "heading"],
  );
  assert.deepEqual(b[1].spans, [{ text: "Pick the " }, { text: "Maverick", style: "bold" }, { text: ": it is cheapest." }]);
  assert.equal(b[2].ordered, false);
  assert.equal(b[2].items.length, 2);
  assert.equal(b[3].ordered, true);
  assert.equal(b[4].level, 3);
});

test("a link shows its words and its address, and stray marks stay as written", () => {
  assert.deepEqual(spans("See [Evo](https://evo.com/m) and `code`, *now*."), [{ text: "See Evo (https://evo.com/m) and " }, { text: "code", style: "code" }, { text: ", " }, { text: "now", style: "italic" }, { text: "." }]);
  assert.deepEqual(spans("2 * 3 * 4 and a_b_c"), [{ text: "2 * 3 * 4 and a_b_c" }]);
  assert.deepEqual(spans("[https://evo.com](https://evo.com)"), [{ text: "https://evo.com" }]);
});
