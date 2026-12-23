import assert from "node:assert/strict";
import { test } from "node:test";
import * as AddedBy from "../src/lib/addedBy.ts";
const { writers } = AddedBy;

test("a memory's row marks each service that added to it, and nothing else", () => {
  assert.deepEqual(writers(["claude", "chatgpt"]), [
    { id: "claude", name: "Claude" },
    { id: "chatgpt", name: "ChatGPT" },
  ]);
  // an older index has no such field; a service this build does not know is not drawn
  assert.deepEqual(writers(undefined), []);
  assert.deepEqual(writers(["someone-new", "claude"]), [{ id: "claude", name: "Claude" }]);
});

test("what was added is grouped by who wrote it, so Claude and ChatGPT each get a tab", () => {
  const { addedGroups } = AddedBy;
  const groups = addedGroups([
    { id: "1", by: "claude" },
    { id: "2", by: "chatgpt" },
    { id: "3" },
    { id: "4", by: "claude" },
  ]);
  assert.deepEqual(
    groups.map((g) => [g.by, g.label, g.items.map((a) => a.id)]),
    [
      ["claude", "Added by Claude", ["1", "4"]],
      ["chatgpt", "Added by ChatGPT", ["2"]],
      ["", "Added", ["3"]],
    ],
  );
  assert.deepEqual(addedGroups([]), []);
});
