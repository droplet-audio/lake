import assert from "node:assert/strict";
import { test } from "node:test";
import { canClose, shouldRestart, updateOffer } from "../src/lib/updateOffer.ts";

const info = (phase, more = {}) => ({
  supported: true, reason: null, current: "0.2.0", channel: "stable", auto: true, consent: "on",
  feed_host: "example.com", last_checked: null, phase, ...more,
});
const input = (phase, more = {}) => ({
  update: info(phase), accepted: null, trying: false, dismissed: null, onSettings: false, busyReason: null, ...more,
});
const available = { state: "available", version: "0.2.1", notes: "", rollback: false };
const downloading = { state: "downloading", version: "0.2.1", done: 5_000_000, total: 20_000_000 };
const ready = { state: "ready", version: "0.2.1", notes: "", rollback: false };
const error = { state: "error", message: "Couldn't reach the update server." };

test("a version a check found is offered, whether or not its download has started or finished", () => {
  for (const phase of [available, downloading, ready]) {
    const offer = updateOffer(input(phase));
    assert.deepEqual(offer, { step: "offer", version: "0.2.1", rollback: false });
    assert.ok(canClose(offer));
  }
  assert.equal(updateOffer(input({ ...ready, rollback: true })).rollback, true);
});

test("nothing is offered when there is no update, or the build cannot update itself", () => {
  for (const state of ["idle", "checking", "up-to-date"]) assert.equal(updateOffer(input({ state })), null);
  // a failed background check is not a reason to interrupt anyone
  assert.equal(updateOffer(input(error)), null);
  assert.equal(updateOffer({ ...input(ready), update: null }), null);
  assert.equal(updateOffer({ ...input(ready), update: info(ready, { supported: false }) }), null);
});

test("the offer never opens over Settings, and opens once the person leaves it", () => {
  assert.equal(updateOffer(input(ready, { onSettings: true })), null);
  assert.equal(updateOffer(input(ready, { onSettings: false })).step, "offer");
});

test("the offer waits while Lake records or imports, so it cannot cover the way to stop", () => {
  assert.equal(updateOffer(input(ready, { busyReason: "Lake will update after you stop recording." })), null);
});

test("a version closed once is not offered again, but a newer one is", () => {
  assert.equal(updateOffer(input(ready, { dismissed: "0.2.1" })), null);
  assert.equal(updateOffer(input({ ...ready, version: "0.2.2" }, { dismissed: "0.2.1" })).version, "0.2.2");
});

test("after Update the download shows its progress and Close is off", () => {
  const offer = updateOffer(input(downloading, { accepted: "0.2.1" }));
  assert.deepEqual(offer, { step: "downloading", version: "0.2.1", done: 5_000_000, total: 20_000_000 });
  assert.equal(canClose(offer), false);
  // pressed, and the backend has not reported the first byte yet
  const starting = updateOffer(input(available, { accepted: "0.2.1", trying: true }));
  assert.deepEqual(starting, { step: "downloading", version: "0.2.1", done: 0, total: null });
  // it stays up over Settings too: the person asked for it
  assert.equal(updateOffer(input(downloading, { accepted: "0.2.1", onSettings: true })).step, "downloading");
});

test("Lake restarts when the download is ready, and only after Update was pressed", () => {
  const accepted = input(ready, { accepted: "0.2.1" });
  assert.equal(updateOffer(accepted).step, "restarting");
  assert.equal(canClose(updateOffer(accepted)), false);
  assert.ok(shouldRestart(accepted));
  // a download a background check finished restarts nothing
  assert.equal(shouldRestart(input(ready)), false);
  // already installing: the restart is not asked for twice
  const installing = input({ state: "installing", version: "0.2.1" }, { accepted: "0.2.1" });
  assert.equal(updateOffer(installing).step, "restarting");
  assert.equal(shouldRestart(installing), false);
});

test("a recording or an import is never cut off: the restart waits and Close comes back", () => {
  const reason = "Lake will update after you stop recording.";
  const busy = input(ready, { accepted: "0.2.1", busyReason: reason });
  const offer = updateOffer(busy);
  assert.deepEqual(offer, { step: "waiting", version: "0.2.1", reason });
  assert.equal(shouldRestart(busy), false);
  assert.ok(canClose(offer));
  // the work ends: now it restarts
  assert.ok(shouldRestart({ ...busy, busyReason: null }));
});

test("a failed download says why, gives Close back and offers Try again", () => {
  const failed = updateOffer(input(error, { accepted: "0.2.1" }));
  assert.deepEqual(failed, { step: "failed", version: "0.2.1", message: error.message });
  assert.ok(canClose(failed));
  assert.equal(shouldRestart(input(error, { accepted: "0.2.1" })), false);
  // Try again was pressed: back to the bar until the backend answers
  const again = updateOffer(input(error, { accepted: "0.2.1", trying: true }));
  assert.equal(again.step, "downloading");
  assert.equal(canClose(again), false);
});

test("the pop-up goes away if the offer does", () => {
  assert.equal(updateOffer(input({ state: "up-to-date" }, { accepted: "0.2.1" })), null);
});
