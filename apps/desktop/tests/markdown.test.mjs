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

test("a table reads as a table, and a line with bars that is no table stays a paragraph", () => {
  const b = blocks("## Resorts\n\n| Resort | Best for |\n|---|:--:|\n| **Alta** | Deep powder |\n| Snowbird | Steep \\| hard |\n\nAfter | not a table");
  assert.deepEqual(
    b.map((x) => x.kind),
    ["heading", "table", "paragraph"],
  );
  assert.deepEqual(b[1].head, [[{ text: "Resort" }], [{ text: "Best for" }]]);
  assert.deepEqual(b[1].rows, [
    [[{ text: "Alta", style: "bold" }], [{ text: "Deep powder" }]],
    [[{ text: "Snowbird" }], [{ text: "Steep | hard" }]],
  ]);
  // a row with fewer cells is filled, one with more is cut to the heading's width
  const ragged = blocks("| a | b |\n|---|---|\n| 1 |\n| 1 | 2 | 3 |")[0];
  assert.deepEqual(ragged.rows, [
    [[{ text: "1" }], []],
    [[{ text: "1" }], [{ text: "2" }]],
  ]);
});

test("a link inside bold text shows its words and address, not its brackets", () => {
  assert.deepEqual(spans("**[Utah Avalanche Center](https://utahavalanchecenter.org):** essential"), [{ text: "Utah Avalanche Center (https://utahavalanchecenter.org):", style: "bold" }, { text: " essential" }]);
});

test("a real answer's table is read: bold cells, inch marks, straight after a bold line", () => {
  const text = [
    "**Latest reports (Wednesday, Dec. 23)**",
    "| Resort | New, 24 hr | New, 48 hr | Base (about Dec. 22) | Lifts open |",
    "|---|---|---|---|---|",
    '| **Park City Mountain** | 8" | 14" | 38" (Dec. 23) | 24/41 |',
    '| **Deer Valley** | 4" | 6" | 26" | 22/31 |',
    "",
    "New snow and lift counts are from [TownLift's roundup](https://townlift.com/weather-snow-report/).",
  ].join("\n");
  const b = blocks(text);
  assert.deepEqual(
    b.map((x) => x.kind),
    ["paragraph", "table", "paragraph"],
  );
  assert.equal(b[1].head.length, 5);
  assert.deepEqual(b[1].rows[0], [[{ text: "Park City Mountain", style: "bold" }], [{ text: '8"' }], [{ text: '14"' }], [{ text: '38" (Dec. 23)' }], [{ text: "24/41" }]]);
  // the same table when the service sends Windows line ends
  assert.equal(blocks(text.replace(/\n/g, "\r\n"))[1].kind, "table");
});
