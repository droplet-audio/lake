import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEFAULT_LAYOUT, LIST_MAX, LIST_MIN, RAIL_COLLAPSED, RAIL_MAX, RAIL_MIN_OPEN,
  clampList, clampRail, parseLayout, railWidth,
} from "../src/lib/layout.ts";

test("the rail is shut until it is opened, and reopens at the width it was left", () => {
  assert.equal(railWidth(DEFAULT_LAYOUT), RAIL_COLLAPSED);
  const open = { ...DEFAULT_LAYOUT, railOpen: true, rail: 300 };
  assert.equal(railWidth(open), 300);
  // shutting it keeps the width for the next time
  const shut = { ...open, railOpen: false };
  assert.equal(railWidth(shut), RAIL_COLLAPSED);
  assert.equal(railWidth({ ...shut, railOpen: true }), 300);
});

test("the open rail drags between the width that fits the names and its limit", () => {
  assert.equal(clampRail(0), RAIL_MIN_OPEN);
  // it can be dragged narrower than the width it first opens at
  assert.ok(RAIL_MIN_OPEN < DEFAULT_LAYOUT.rail);
  assert.equal(clampRail(180), 180);
  assert.equal(clampRail(300.4), 300);
  assert.equal(clampRail(9999), RAIL_MAX);
});

test("the list stays within its limits", () => {
  assert.equal(clampList(10), LIST_MIN);
  assert.equal(clampList(5000), LIST_MAX);
  assert.equal(clampList(401.4), 401);
});

test("a stored layout is read back, and a broken one falls back to the defaults", () => {
  assert.deepEqual(parseLayout(JSON.stringify({ railOpen: true, rail: 310, list: 500 })), { railOpen: true, rail: 310, list: 500 });
  assert.deepEqual(parseLayout(null), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout("{not json"), DEFAULT_LAYOUT);
  assert.deepEqual(parseLayout(JSON.stringify({ rail: "wide", list: null, railOpen: "yes" })), DEFAULT_LAYOUT);
  // out of range values are pulled back in, so a window can never open unusable
  assert.deepEqual(parseLayout(JSON.stringify({ railOpen: true, rail: 20, list: 1 })), {
    railOpen: true, rail: RAIL_MIN_OPEN, list: LIST_MIN,
  });
});
