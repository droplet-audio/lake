import assert from "node:assert/strict";
import { test } from "node:test";
import { runsByDay } from "../src/lib/runs.ts";

const day = (iso) => iso.slice(0, 10);
const run = (at, rule, undone = false) => ({ at, rule, undone });

test("rule runs come the latest first, under the day they happened", () => {
  const days = runsByDay(
    [run("2026-12-20T09:00:00Z", "a"), run("2026-12-21T18:00:00Z", "b"), run("2026-12-21T08:00:00Z", "c"), run("2026-12-19T12:00:00Z", "d")],
    day,
  );
  assert.deepEqual(days.map((d) => [d.day, d.runs.map((r) => r.rule)]), [
    ["2026-12-21", ["b", "c"]],
    ["2026-12-20", ["a"]],
    ["2026-12-19", ["d"]],
  ]);
});

test("a run that was taken back is not listed", () => {
  const days = runsByDay([run("2026-12-21T18:00:00Z", "b", true), run("2026-12-21T08:00:00Z", "c")], day);
  assert.deepEqual(days.map((d) => d.runs.map((r) => r.rule)), [["c"]]);
  assert.deepEqual(runsByDay([run("2026-12-21T18:00:00Z", "b", true)], day), []);
});
