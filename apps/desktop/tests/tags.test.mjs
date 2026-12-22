import assert from "node:assert/strict";
import { test } from "node:test";
import { tagCounts, tagQuery, withTag } from "../src/lib/tags.ts";

const memories = [
  { id: "m1", tags: ["idea", "Task"] },
  { id: "m2", tags: ["task"] },
  { id: "m3", tags: [] },
  { id: "m4", tags: ["ideas-for-later"] },
];

test("a search that starts with # asks for a tag", () => {
  assert.equal(tagQuery("#idea"), "idea");
  assert.equal(tagQuery("  #Task "), "task");
  assert.equal(tagQuery("#"), "");
  assert.equal(tagQuery("idea"), null);
  assert.equal(tagQuery("call #2"), null);
});

test("a tag search lists the memories carrying it, narrowing as it is typed", () => {
  assert.deepEqual(withTag(memories, "task").map((m) => m.id), ["m1", "m2"]);
  assert.deepEqual(withTag(memories, "idea").map((m) => m.id), ["m1", "m4"]);
  assert.deepEqual(withTag(memories, "").map((m) => m.id), ["m1", "m2", "m4"]);
  assert.deepEqual(withTag(memories, "nope"), []);
});

test("tags in use are counted, the most used first", () => {
  assert.deepEqual(tagCounts([{ tags: ["b"] }, { tags: ["a", "b"] }, { tags: ["a", "a", "c"] }]), [
    { tag: "a", count: 2 },
    { tag: "b", count: 2 },
    { tag: "c", count: 1 },
  ]);
});
