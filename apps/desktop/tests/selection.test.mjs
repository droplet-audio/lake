import assert from "node:assert/strict";
import { test } from "node:test";
import { afterDelete, deleteEach, NONE, range, still, targets, toggle } from "../src/lib/selection.ts";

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

test("the open memory's nearest neighbour that stays takes its place, the next one first", () => {
  assert.equal(afterDelete(list, "c", new Set(["c"])), "d");
  assert.equal(afterDelete(list, "c", new Set(["c", "d", "e"])), "b");
  assert.equal(afterDelete(list, "c", new Set(list)), null);
  // an open memory that stays, stays open
  assert.equal(afterDelete(list, "a", new Set(["c"])), "a");
});

test("deleting several never leaves a deleted memory open", async () => {
  // Lake said "memory … not found": the open memory was deleted first and was
  // still the one shown, and so asked for, while the others were going.
  let open = "b";
  const left = new Set(list);
  const askedForMissing = [];
  const remove = async (id) => {
    left.delete(id);
    // the host says the memory changed; the view reads the one that is open
    if (open && !left.has(open)) askedForMissing.push(open);
  };
  const { gone, error } = await deleteEach(["b", "c", "d"], list, open, remove, (id) => (open = id));
  assert.deepEqual(gone, ["b", "c", "d"]);
  assert.equal(error, undefined);
  assert.deepEqual(askedForMissing, []);
  assert.equal(open, "e");
});

test("a delete that fails stops there, and the open memory comes back if it is still there", async () => {
  let open = "c";
  const remove = async (id) => {
    if (id === "c") throw "no";
  };
  const { gone, error } = await deleteEach(["b", "c", "d"], list, open, remove, (id) => (open = id));
  assert.deepEqual(gone, ["b"]);
  assert.equal(error, "no");
  assert.equal(open, "c");
});
