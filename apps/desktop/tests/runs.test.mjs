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

test("a step still running in the background reads as working, not as failed", async () => {
  const { didLine } = await import("../src/lib/runs.ts");
  // what the engine records while Claude is still writing: not done yet, so ok is false
  const claude = didLine({ action: "anthropic.ask", ok: false, note: "runs in the background", state: "queued" });
  assert.deepEqual(claude, { text: "Claude is working on it…", failed: false });
  assert.equal(didLine({ action: "openai.ask", ok: false, note: "runs in the background", state: "queued" }).text, "ChatGPT is working on it…");
  assert.equal(didLine({ action: "script.run", ok: false, note: "runs in the background", state: "queued" }).text, "Working on it in the background");
  // waiting for a yes, and a no, are not failures either
  assert.equal(didLine({ action: "note.append", ok: false, note: "x", state: "waiting" }).failed, false);
  assert.equal(didLine({ action: "note.append", ok: false, note: "x", state: "declined" }).failed, false);
  // a real failure still says so, and a done step says what it did
  assert.deepEqual(didLine({ action: "anthropic.ask", ok: false, note: "the key was refused", state: "failed" }), { text: "Could not: the key was refused", failed: true });
  assert.deepEqual(didLine({ action: "tag.add", ok: true, note: "tagged idea" }), { text: "Tagged idea", failed: false });
});
