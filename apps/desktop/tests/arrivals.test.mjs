import assert from "node:assert/strict";
import { test } from "node:test";
import { arrivalNotice, arrived } from "../src/lib/arrivals.ts";
import { strings } from "../src/strings.ts";

const day = (iso) => iso.slice(0, 10);
const label = (key) => (key === "2026-12-29" ? "Today" : `day ${key}`);
const clip = (id, when, source_kind = "droplet", created_at = when) => ({ id, when, source_kind, created_at });

test("a Droplet clip imported since the list was last read has arrived; a file, or a clip that was there, has not", () => {
  const before = [clip("b", "2026-12-21T02:49:00Z", "droplet", "2026-12-21T02:50:44Z"), clip("a", "2026-12-20T19:42:31Z", "file")];
  const now = [
    clip("d", "2026-12-29T21:43:50Z", "droplet", "2026-12-29T21:45:19Z"),
    clip("c", "2026-12-29T04:05:07Z", "file"),
    ...before.slice(0, 1),
    // recorded nine days ago, synced today
    clip("e", "2026-12-21T02:59:16Z", "droplet", "2026-12-29T21:45:17Z"),
    ...before.slice(1),
  ];
  assert.deepEqual(arrived(before, now), ["d", "e"]);
  assert.deepEqual(arrived(now, now), []);
  // the first clips of an empty library
  assert.deepEqual(arrived([], now), ["d", "b", "e"]);
});

test("a clip imported long ago that only moved into the list has not arrived", () => {
  // the list holds the newest 500: deleting one lets an older one in
  const before = [clip("new", "2026-12-29T21:43:50Z", "droplet", "2026-12-29T21:45:19Z"), clip("gone", "2026-12-28T10:00:00Z", "file")];
  const now = [before[0], clip("old", "2026-03-01T09:00:00Z", "droplet", "2026-03-01T18:00:00Z")];
  assert.deepEqual(arrived(before, now), []);
});

test("the bar says how many clips came in and which day they are under, and Show opens the newest", () => {
  const byId = new Map(
    [clip("old", "2026-12-21T02:59:16Z"), clip("older", "2026-12-21T02:49:00Z"), clip("new", "2026-12-29T21:43:50Z")].map((m) => [m.id, m]),
  );
  assert.deepEqual(arrivalNotice(["old"], byId, day, label), {
    text: strings.notice.clipsArrived(1, "day 2026-12-21", "day 2026-12-21"),
    show: "old",
  });
  assert.equal(strings.notice.clipsArrived(1, "Sunday, December 20", "Sunday, December 20"), "1 clip from your Droplet is in the Timeline under Sunday, December 20.");
  assert.deepEqual(arrivalNotice(["older", "old"], byId, day, label), {
    text: "2 clips from your Droplet are in the Timeline under day 2026-12-21.",
    show: "old",
  });
  // clips of several days: from the oldest day to the newest, whatever order they came in
  assert.deepEqual(arrivalNotice(["old", "new", "older"], byId, day, label), {
    text: "3 clips from your Droplet are in the Timeline, from day 2026-12-21 to Today.",
    show: "new",
  });
});

test("a clip deleted since no longer counts, and with none left there is no bar", () => {
  const byId = new Map([["kept", clip("kept", "2026-12-29T21:43:50Z")]]);
  assert.equal(arrivalNotice(["gone", "kept"], byId, day, label)?.text, "1 clip from your Droplet is in the Timeline under Today.");
  assert.equal(arrivalNotice(["gone"], byId, day, label), null);
  assert.equal(arrivalNotice([], byId, day, label), null);
});
