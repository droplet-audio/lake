import assert from "node:assert/strict";
import { test } from "node:test";
import { modelStage } from "../src/lib/modelProgress.ts";

test("a download that has not said its size yet is starting", () => {
  assert.deepEqual(modelStage({ done: 0, total: 0 }), { stage: "starting", fraction: 0 });
});

test("a download shows how much of the model has arrived", () => {
  assert.deepEqual(modelStage({ done: 122, total: 488 }), { stage: "downloading", fraction: 0.25 });
  assert.deepEqual(modelStage({ step: "download", done: 488, total: 488 }), { stage: "downloading", fraction: 1 });
});

test("after the last byte the card names the check and the unpack, each from its own start", () => {
  // the whole download is in, and the card must not go on saying "488 MB of 488 MB"
  assert.deepEqual(modelStage({ step: "check", done: 0, total: 488 }), { stage: "checking", fraction: 0 });
  assert.deepEqual(modelStage({ step: "unpack", done: 244, total: 488 }), { stage: "unpacking", fraction: 0.5 });
  assert.deepEqual(modelStage({ step: "unpack", done: 488, total: 488 }), { stage: "unpacking", fraction: 1 });
});

test("a count past the end never overfills the bar", () => {
  assert.equal(modelStage({ step: "unpack", done: 600, total: 488 }).fraction, 1);
});
