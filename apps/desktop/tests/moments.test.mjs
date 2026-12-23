import assert from "node:assert/strict";
import { test } from "node:test";
import { daysAgo, hitWords, inMoment, landingOf, onlyClose, quoteParts, sinceOf } from "../src/lib/moments.ts";

const moment = (over = {}) => ({
  start_ms: 1000,
  end_ms: 9000,
  snippet: "the [lease] ends in March",
  speaker: null,
  score: 0.9,
  all_words: true,
  in_title: false,
  by_meaning: false,
  near: [],
  fit: "words",
  ...over,
});
const hit = (id, over = {}, more = []) => ({ id, rank: 0, more, ...moment(over) });

test("the list says so when nothing has every typed word", () => {
  assert.equal(onlyClose([]), false);
  assert.equal(onlyClose([hit("a", { all_words: false, fit: "some" }), hit("b", { by_meaning: true, all_words: false, fit: "meaning" })]), true);
  assert.equal(onlyClose([hit("a", { all_words: false, fit: "some" }), hit("b", { all_words: false, near: ["lease"], fit: "near" })]), false);
  assert.equal(onlyClose([hit("a")]), false);
});

test("how long ago goes by the calendar, not by 24 hours", () => {
  const at = (h, m = 0) => new Date(2026, 11, 22, h, m).getTime();
  // recorded yesterday evening, looked at this evening and early this morning
  const yesterdayEvening = new Date(2026, 11, 21, 21, 30).toISOString();
  assert.equal(daysAgo(yesterdayEvening, at(19, 24)), 1);
  assert.equal(daysAgo(yesterdayEvening, at(0, 5)), 1);
  assert.equal(daysAgo(new Date(2026, 11, 22, 0, 1).toISOString(), at(23, 59)), 0);
  assert.equal(daysAgo(new Date(2026, 11, 20, 23, 59).toISOString(), at(0, 1)), 2);
});

test("a quote is cut into matched words and figures", () => {
  const parts = quoteParts("…rent is $2,400 from the [1st] of [March] at 9:30…");
  assert.deepEqual(
    parts.filter((p) => p.figure).map((p) => p.text),
    ["$2,400", "1st", "9:30"],
  );
  assert.deepEqual(
    parts.filter((p) => p.hit).map((p) => p.text),
    ["1st", "March"],
  );
  // a digit inside a name is not a figure
  assert.equal(quoteParts("the rev A3 boards and 5 more").filter((p) => p.figure).length, 1);
  assert.equal(parts.map((p) => p.text).join(""), "…rent is $2,400 from the 1st of March at 9:30…");
});

test("the matched words of a quote are marked again in the opened memory", () => {
  assert.deepEqual([...hitWords("So the [Lease,] he said, and the [land lord]")].sort(), ["land", "lease", "lord"]);
});

test("a memory opens at the clicked moment, with a tick for each moment that fits", () => {
  const second = moment({ start_ms: 60_000, end_ms: 70_000 });
  const h = hit("a", {}, [second, moment({ start_ms: 0, end_ms: 0, in_title: true })]);
  const landing = landingOf(h, second, true, 3);
  assert.equal(landing.start_ms, 60_000);
  assert.deepEqual(landing.ticks, [1000, 60_000]);
  assert.equal(landing.play, true);
  assert.equal(landingOf(h, h.more[1], false, 4), null);
});

test("the segments a moment overlaps are the ones marked", () => {
  const at = { start_ms: 1000, end_ms: 9000 };
  assert.equal(inMoment({ start_ms: 0, end_ms: 1000 }, at), false);
  assert.equal(inMoment({ start_ms: 800, end_ms: 1200 }, at), true);
  assert.equal(inMoment({ start_ms: 9000, end_ms: 9500 }, at), false);
});

test("the history names results in the order of the list, and what was opened", async () => {
  const { openedOf, shownOf, stamp } = await import("../src/lib/moments.ts");
  const other = moment({ start_ms: 60_000, end_ms: 70_000 });
  const hits = [hit("a"), hit("b", {}, [other]), hit("t", { start_ms: 0, end_ms: 0, in_title: true }), ...Array.from({ length: 12 }, (_, i) => hit(`x${i}`))];
  assert.equal(shownOf(hits).length, 10);
  assert.deepEqual(shownOf(hits)[1], { id: "b", start_ms: 1000, end_ms: 9000 });
  assert.deepEqual(shownOf(hits)[2], { id: "t", start_ms: 0, end_ms: 0, in_title: true });
  const when = stamp(new Date("2026-12-22T10:00:05.678Z"));
  assert.equal(when, "2026-12-22T10:00:05Z");
  assert.deepEqual(openedOf(hits, "b", other, true, when), { at: when, id: "b", start_ms: 60_000, end_ms: 70_000, rank: 1, moment: 1, played: true });
  assert.deepEqual(openedOf(hits, "a", hits[0], false, when), { at: when, id: "a", start_ms: 1000, end_ms: 9000, rank: 0, moment: 0, played: false });
  assert.equal(openedOf(hits, "gone", other, false, when), null);
});

test("a period starts at the start of a day, counted on this computer's clock", () => {
  const now = new Date(2026, 11, 22, 16, 30);
  assert.equal(sinceOf("any", now), null);
  assert.equal(Date.parse(sinceOf("week", now)), new Date(2026, 11, 15).getTime());
  assert.equal(Date.parse(sinceOf("month", now)), new Date(2026, 10, 22).getTime());
  assert.equal(Date.parse(sinceOf("year", now)), new Date(2025, 11, 22).getTime());
  // a moment Lake's search can read
  assert.match(sinceOf("week", now), /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/);
});
