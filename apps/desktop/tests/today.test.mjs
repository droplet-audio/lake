import assert from "node:assert/strict";
import { test } from "node:test";
import { completed, groupByLabel, latestDay, needsYou, todosOf, undoLeavesScript } from "../src/lib/today.ts";

const day = (iso) => iso.slice(0, 10);
const ORDER = ["conversation", "reminder", "research", "memory"];

test("Today is the newest day that has memories, whatever order they come in", () => {
  assert.equal(latestDay([], day), null);
  assert.equal(
    latestDay([{ when: "2026-12-18T09:00:00Z" }, { when: "2026-12-21T17:12:00Z" }, { when: "2026-12-20T08:00:00Z" }], day),
    "2026-12-21",
  );
});

test("a memory sits under one label, the first in Lake's order, and unfinished ones come last", () => {
  const items = [
    { id: "a", labels: ["reminder", "conversation"], status: "done" },
    { id: "b", labels: ["memory"], status: "done" },
    { id: "c", labels: [], status: "transcribing" },
    { id: "d", labels: ["research"], status: "failed" },
    { id: "e", labels: ["reminder"], status: "done" },
  ];
  const groups = groupByLabel(items, ORDER);
  assert.deepEqual(groups.map((g) => [g.label, g.items.map((m) => m.id)]), [
    ["conversation", ["a"]],
    ["reminder", ["e"]],
    ["memory", ["b"]],
    ["", ["c", "d"]],
  ]);
});

const base = { status: "done", actions: [], needs: [], done: {} };

test("Needs you lists failures first, then open to-dos Lake heard and those a rule added, never a voice to name", () => {
  const needs = needsYou([
    { ...base, id: "m1", actions: ["Order the gaskets", "Send the files"] },
    { ...base, id: "m2", needs: [{ text: "Dentist", by: "rule:default.reminders" }] },
    { ...base, id: "m3", newVoices: [{ id: "S1", talk_ms: 240000 }] }, // ignored: naming is never asked for
    { ...base, id: "m4", status: "failed", actions: ["never shown"] },
    { ...base, id: "m5", status: "transcribing", needs: [{ text: "not yet", by: "rule:x" }] },
  ]);
  assert.deepEqual(needs.map((n) => [n.kind, n.memoryId, n.text, n.rule]), [
    ["failed", "m4", undefined, undefined],
    ["action", "m1", "Order the gaskets", null],
    ["action", "m1", "Send the files", null],
    ["action", "m2", "Dentist", "default.reminders"],
  ]);
});

test("what the memory holds as ticked off leaves Needs you, and only that", () => {
  const inputs = [
    { ...base, id: "m1", actions: ["Order the gaskets", "Send the files"], done: { "Order the gaskets": "2026-12-21T10:00:00Z" } },
    { ...base, id: "m2", needs: [{ text: "Dentist", by: "rule:default.reminders" }], done: { Dentist: "2026-12-21T12:00:00Z" } },
  ];
  assert.deepEqual(needsYou(inputs).map((n) => n.text), ["Send the files"]);
  assert.deepEqual(todosOf({ actions: ["a"], needs: [{ text: "b" }] }), ["a", "b"]);
  assert.deepEqual(todosOf({ actions: ["a"] }), ["a"]);
});

test("Done lists the day's ticked-off to-dos, the latest first", () => {
  const inputs = [
    { ...base, id: "m1", actions: ["Order the gaskets", "Send the files"], done: { "Order the gaskets": "2026-12-21T10:00:00Z" } },
    { ...base, id: "m2", needs: [{ text: "Dentist", by: "rule:default.reminders" }], done: { Dentist: "2026-12-21T12:00:00Z" } },
    // a tick on a to-do the memory no longer has says nothing
    { ...base, id: "m3", actions: ["Call Tom"], done: { "An old to-do": "2026-12-21T13:00:00Z" } },
    { ...base, id: "m4", status: "failed", actions: ["x"], done: { x: "2026-12-21T14:00:00Z" } },
  ];
  assert.deepEqual(completed(inputs).map((c) => [c.memoryId, c.text]), [
    ["m2", "Dentist"],
    ["m1", "Order the gaskets"],
  ]);
  // nothing is in both lists
  const open = new Set(needsYou(inputs).map((n) => n.key));
  assert.ok(completed(inputs).every((c) => !open.has(c.key)));
});

test("Undo says so when a script's work would stay", () => {
  const did = (action, ok = true) => ({ action, ok });
  assert.equal(undoLeavesScript({ memory_id: "m", did: [did("label.add"), did("script.run")] }), true);
  assert.equal(undoLeavesScript({ memory_id: "m", did: [did("label.add"), did("script.run", false)] }), false);
  assert.equal(undoLeavesScript({ memory_id: "m", did: [did("note.append")] }), false);
});

test("a step of a rule that asks carries what it asks, and only an own-space step starts with Don't ask again ticked", async () => {
  const { showValue, stopAskingByDefault, typedValue } = await import("../src/lib/today.ts");
  const ask = { kind: "approve", rule: "skis", step: 2, reach: "own" };
  const needs = needsYou([
    { ...base, id: "m1", needs: [{ text: "Ski deals wants to send step 2", by: "rule:skis", ask }, { text: "Dentist", by: "rule:default.reminders" }] },
  ]);
  assert.deepEqual(needs[0].ask, ask);
  assert.equal("ask" in needs[1], false);
  assert.equal(stopAskingByDefault(ask), true);
  assert.equal(stopAskingByDefault({ ...ask, reach: "others" }), false);
  assert.equal(stopAskingByDefault({ ...ask, kind: "failed" }), false);
  // values show as the person would write them, and what they type keeps its kind
  assert.deepEqual([showValue("Evo"), showValue(449.99), showValue(null), showValue(true)], ["Evo", "449.99", "", "true"]);
  assert.deepEqual([typedValue("399", 449.99), typedValue("cheap", 449.99), typedValue("399", "449"), typedValue(" ", "x"), typedValue("false", true)], [399, "cheap", "399", null, false]);
});
