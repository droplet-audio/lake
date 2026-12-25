import assert from "node:assert/strict";
import { test } from "node:test";
import { forgetOffered, markOffered, offersTouchId, wasOffered } from "../src/lib/touchIdOffer.ts";

function storage(start = {}) {
  const kept = new Map(Object.entries(start));
  return { getItem: (k) => kept.get(k) ?? null, setItem: (k, v) => void kept.set(k, v) };
}

test("Touch ID is offered where a fingerprint could open the library and does not yet", () => {
  // after protecting it, and after the passphrase opened it
  assert.equal(offersTouchId("off", "setup", false), true);
  assert.equal(offersTouchId("off", "passphrase", false), true);
  // not twice, not when it is on already, not where there is no reader
  assert.equal(offersTouchId("off", "passphrase", true), false);
  assert.equal(offersTouchId("on", "passphrase", false), false);
  assert.equal(offersTouchId("on", "touch_id", false), false);
  assert.equal(offersTouchId("unavailable", "passphrase", false), false);
  assert.equal(offersTouchId("unavailable", "setup", false), false);
});

test("that Touch ID was offered is remembered for that library only", () => {
  const store = storage();
  assert.equal(wasOffered("/Users/a/Lake", store), false);
  markOffered("/Users/a/Lake", store);
  markOffered("/Users/a/Lake", store);
  assert.equal(wasOffered("/Users/a/Lake", store), true);
  assert.equal(wasOffered("/Users/a/Other", store), false);
  assert.equal(store.getItem("lake.touch-id-offered"), '["/Users/a/Lake"]');
  markOffered("/Users/a/Other", store);
  assert.equal(wasOffered("/Users/a/Lake", store), true);
  assert.equal(wasOffered("/Users/a/Other", store), true);
  // protection turned off: protecting that library again offers it again
  forgetOffered("/Users/a/Lake", store);
  assert.equal(wasOffered("/Users/a/Lake", store), false);
  assert.equal(wasOffered("/Users/a/Other", store), true);
});

test("a note that cannot be read means it is offered again, and is replaced", () => {
  const store = storage({ "lake.touch-id-offered": "not json" });
  assert.equal(wasOffered("/Users/a/Lake", store), false);
  markOffered("/Users/a/Lake", store);
  assert.equal(wasOffered("/Users/a/Lake", store), true);
  assert.equal(wasOffered("/Users/a/Lake", storage({ "lake.touch-id-offered": '{"a":1}' })), false);
});
