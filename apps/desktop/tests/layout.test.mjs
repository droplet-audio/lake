import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEFAULT_LAYOUT, LIST_MAX, LIST_MIN, RAIL_COLLAPSED, RAIL_MAX, RAIL_MIN_OPEN, SIDE_MAX, SIDE_MIN,
  clampList, clampRail, clampSide, parseLayout, railCollapsed, toggleRail,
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

test("the list and the map's side panel stay within their limits", () => {
  assert.equal(clampList(10), LIST_MIN);
  assert.equal(clampList(5000), LIST_MAX);
  assert.equal(clampList(401.4), 401);
  assert.equal(clampSide(10), SIDE_MIN);
  assert.equal(clampSide(5000), SIDE_MAX);
});

test("a stored layout is read back, and a broken one falls back to the defaults", () => {
  assert.deepEqual(parseLayout(JSON.stringify({ rail: 210, list: 500, side: 320 })), { rail: 210, list: 500, side: 320 });
  assert.deepEqual(parseLayout(null), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout("{not json"), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout(JSON.stringify({ rail: "wide", list: null })), DEFAULT_LAYOUT);
  // out of range values are pulled back in, so a window can never open unusable
  assert.deepEqual(parseLayout(JSON.stringify({ rail: 100, list: 1, side: 99999 })), {
    rail: RAIL_COLLAPSED, list: LIST_MIN, side: SIDE_MAX,
  });
});
