import assert from "node:assert/strict";
import { test } from "node:test";
import { NONE, range, still, targets, toggle } from "../src/lib/selection.ts";

const list = ["a", "b", "c", "d", "e"];
const ids = (p) => [...p.ids].sort();

test("a Cmd click adds a memory to the pick and a second one takes it out", () => {
  let p = toggle(NONE, "b", null);
  assert.deepEqual(ids(p), ["b"]);
  p = toggle(p, "d", null);
  assert.deepEqual(ids(p), ["b", "d"]);
  p = toggle(p, "b", null);
  assert.deepEqual(ids(p), ["d"]);
});

test("the memory already open is picked along with the first Cmd click", () => {
  assert.deepEqual(ids(toggle(NONE, "c", "a")), ["a", "c"]);
  // Cmd-clicking the open one itself picks just it
  assert.deepEqual(ids(toggle(NONE, "a", "a")), ["a"]);
});

test("a Shift click takes everything between the last click and this one, either way round", () => {
  const p = toggle(NONE, "b", null);
  assert.deepEqual(ids(range(p, list, "d", null)), ["b", "c", "d"]);
  assert.deepEqual(ids(range(toggle(NONE, "d", null), list, "a", null)), ["a", "b", "c", "d"]);
  // a second Shift click measures from the same place
  assert.deepEqual(ids(range(range(p, list, "e", null), list, "c", null)), ["b", "c"]);
  // with nothing clicked yet it measures from the open memory
  assert.deepEqual(ids(range(NONE, list, "c", "a")), ["a", "b", "c"]);
});

test("a memory that left the list is no longer picked", () => {
  const p = range(toggle(NONE, "a", null), list, "c", null);
  assert.deepEqual(ids(still(p, ["a", "c", "e"])), ["a", "c"]);
  assert.equal(still(p, list), p);
});

test("a right click acts on the whole pick only when it lands on a picked memory", () => {
  const p = toggle(toggle(NONE, "a", null), "b", null);
  assert.deepEqual(targets(p, "b").sort(), ["a", "b"]);
  assert.deepEqual(targets(p, "e"), ["e"]);
});
