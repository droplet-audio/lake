import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEFAULT_LAYOUT, LIST_MAX, LIST_MIN, RAIL_COLLAPSED, RAIL_MAX, RAIL_MIN_OPEN,
  clampList, clampRail, dragRail, railOpenness, parseLayout, railCollapsed, toggleRail,
} from "../src/lib/layout.ts";

test("the rail snaps shut when dragged narrow and opens with names when dragged wide", () => {
  assert.equal(clampRail(0), RAIL_COLLAPSED);
  assert.equal(clampRail(RAIL_COLLAPSED + 20), RAIL_COLLAPSED);
  assert.equal(clampRail(130), RAIL_MIN_OPEN);
  assert.equal(clampRail(200), 200);
  assert.equal(clampRail(9999), RAIL_MAX);
  assert.equal(railCollapsed(clampRail(60)), true);
  assert.equal(railCollapsed(clampRail(200)), false);
});

test("a double click on the rail's divider opens it, the next one shuts it", () => {
  assert.equal(toggleRail(RAIL_COLLAPSED), RAIL_MIN_OPEN);
  assert.equal(toggleRail(220), RAIL_COLLAPSED);
});

test("the list stays within its limits", () => {
  assert.equal(clampList(10), LIST_MIN);
  assert.equal(clampList(5000), LIST_MAX);
  assert.equal(clampList(401.4), 401);
});

test("a stored layout is read back, and a broken one falls back to the defaults", () => {
  assert.deepEqual(parseLayout(JSON.stringify({ rail: 210, list: 500 })), { rail: 210, list: 500 });
  assert.deepEqual(parseLayout(null), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout("{not json"), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout(JSON.stringify({ rail: "wide", list: null })), DEFAULT_LAYOUT);
  // out of range values are pulled back in, so a window can never open unusable
  assert.deepEqual(parseLayout(JSON.stringify({ rail: 100, list: 1 })), {
    rail: RAIL_COLLAPSED, list: LIST_MIN,
  });
});

test("while dragged the rail follows the pointer, and comes to rest open or shut when let go", () => {
  // no jump mid-drag: every width between shut and the limit is allowed
  assert.equal(dragRail(90), 90);
  assert.equal(dragRail(140), 140);
  assert.equal(dragRail(10), RAIL_COLLAPSED);
  assert.equal(dragRail(9999), RAIL_MAX);
  // let go: narrower than halfway shuts, wider opens
  assert.equal(clampRail(dragRail(90)), RAIL_COLLAPSED);
  assert.equal(clampRail(dragRail(140)), RAIL_MIN_OPEN);
});

test("the names fade in with the rail's width", () => {
  assert.equal(railOpenness(RAIL_COLLAPSED), 0);
  assert.equal(railOpenness((RAIL_COLLAPSED + RAIL_MIN_OPEN) / 2), 0.5);
  assert.equal(railOpenness(RAIL_MIN_OPEN), 1);
  assert.equal(railOpenness(RAIL_MAX), 1);
});
