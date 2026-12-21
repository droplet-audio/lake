import assert from "node:assert/strict";
import { test } from "node:test";
import { actionKey, groupByLabel, latestDay, needsYou } from "../src/lib/today.ts";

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

const base = { status: "done", labels: ["memory"], actions: [], reminder: null, newVoices: [] };

test("Needs you lists failures first, then open actions, bare reminders and unnamed voices", () => {
  const needs = needsYou(
    [
      { ...base, id: "m1", labels: ["conversation", "reminder"], actions: ["Order the gaskets", "Send the files"] },
      { ...base, id: "m2", labels: ["reminder"], reminder: "book the dentist" },
      { ...base, id: "m3", newVoices: [{ id: "S1", talk_ms: 240000 }] },
      { ...base, id: "m4", status: "failed", actions: ["never shown"] },
      { ...base, id: "m5", status: "transcribing", labels: ["reminder"] },
    ],
    new Set(),
  );
  assert.deepEqual(needs.map((n) => [n.kind, n.memoryId]), [
    ["failed", "m4"],
    ["action", "m1"],
    ["action", "m1"],
    ["reminder", "m2"],
    ["voice", "m3"],
  ]);
  assert.equal(needs[3].text, "book the dentist");
  assert.equal(needs[4].talk_ms, 240000);
});

test("what the person marked done leaves Needs you, and only that", () => {
  const inputs = [
    { ...base, id: "m1", actions: ["Order the gaskets", "Send the files"] },
    { ...base, id: "m2", labels: ["reminder"] },
  ];
  const all = needsYou(inputs, new Set());
  assert.equal(all.length, 3);
  const done = new Set([actionKey("m1", "Order the gaskets"), all[2].key]);
  const left = needsYou(inputs, done);
  assert.deepEqual(left.map((n) => n.kind === "action" && n.text), ["Send the files"]);
});
