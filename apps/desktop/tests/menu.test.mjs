import assert from "node:assert/strict";
import { test } from "node:test";
import { menuFor, placeMenu } from "../src/lib/menu.ts";

test("a text field keeps the system's menu", () => {
  assert.equal(menuFor({ editable: true, selection: true, memory: true }), null);
});

test("empty space gets no menu at all, never the webview's Reload", () => {
  assert.deepEqual(menuFor({ editable: false, selection: false, memory: false }), []);
});

test("selected text can be copied, a memory opened, copied or shown in its folder", () => {
  assert.deepEqual(menuFor({ editable: false, selection: true, memory: false }), ["copy"]);
  assert.deepEqual(menuFor({ editable: false, selection: false, memory: true }), ["open", "copyTitle", "reveal"]);
  assert.deepEqual(menuFor({ editable: false, selection: true, memory: true }), ["copy", "open", "copyTitle", "reveal"]);
});

test("a row in the Timeline or a label's list can be deleted from the menu, a card in Today cannot", () => {
  assert.deepEqual(menuFor({ editable: false, selection: false, memory: true, deletes: 1 }), ["open", "copyTitle", "reveal", "delete"]);
  assert.deepEqual(menuFor({ editable: false, selection: false, memory: true, deletes: 0 }), ["open", "copyTitle", "reveal"]);
});

test("with several memories picked the menu offers what applies to all of them", () => {
  assert.deepEqual(menuFor({ editable: false, selection: false, memory: true, deletes: 3 }), ["delete"]);
});

test("a menu opened near an edge stays inside the window", () => {
  assert.deepEqual(placeMenu(100, 100, 180, 90, 1180, 760), { left: 100, top: 100 });
  assert.deepEqual(placeMenu(1170, 750, 180, 90, 1180, 760), { left: 994, top: 664 });
  assert.deepEqual(placeMenu(-5, -5, 180, 90, 1180, 760), { left: 6, top: 6 });
});
