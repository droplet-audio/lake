import assert from "node:assert/strict";
import { test } from "node:test";
import { noticeAfterRecording } from "../src/lib/recording.ts";
import { strings } from "../src/strings.ts";

test("a recording that was kept puts no bar across the top", () => {
  assert.equal(noticeAfterRecording(true), null);
});

test("a recording too short to keep is said", () => {
  assert.equal(noticeAfterRecording(false), strings.notice.recordingTooShort);
});
