import assert from "node:assert/strict";
import { test } from "node:test";
import { insert, lead, wrap } from "../src/lib/prompt.ts";

test("bold goes on around the selection and comes off again", () => {
  const on = wrap({ text: "find the best deals", start: 9, end: 13 }, "**");
  assert.deepEqual(on, { text: "find the **best** deals", start: 11, end: 15 });
  assert.deepEqual(wrap(on, "**"), { text: "find the best deals", start: 9, end: 13 });
});

test("a list mark leads every selected line, and comes off when all have it", () => {
  const text = "Pick one\nprice\nlink";
  const listed = lead({ text, start: 10, end: 17 }, "- ");
  assert.equal(listed.text, "Pick one\n- price\n- link");
  assert.equal(lead(listed, "- ").text, text);
  assert.equal(lead({ text: "Title", start: 0, end: 0 }, "## ").text, "## Title");
});

test("a chip replaces what is selected and leaves the caret after it", () => {
  assert.deepEqual(insert({ text: "Read X now", start: 5, end: 6 }, "{{ text }}"), { text: "Read {{ text }} now", start: 15, end: 15 });
});
