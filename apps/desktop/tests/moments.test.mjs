import assert from "node:assert/strict";
import { test } from "node:test";
import { fitOf, groupHits, hitWords, inMoment, landingOf, quoteParts } from "../src/lib/moments.ts";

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

test("results go under the reason Lake gives", () => {
  assert.equal(fitOf(moment()), "words");
  // one near spelling beside a missing word is a missing word: Lake decides, not the list of near words
  assert.equal(fitOf(moment({ all_words: false, near: ["lease"], fit: "some" })), "some");
  assert.equal(fitOf(moment({ all_words: false, near: ["lease"], fit: "near" })), "near");
});

test("groups keep the search's order and leave empty headings out", () => {
  const groups = groupHits([hit("a", { by_meaning: true, all_words: false, fit: "meaning" }), hit("b"), hit("c", { all_words: false, near: ["x"], fit: "near" }), hit("d")]);
  assert.deepEqual(
    groups.map((g) => [g.fit, g.hits.map((h) => h.id)]),
    [
      ["words", ["b", "d"]],
      ["near", ["c"]],
      ["meaning", ["a"]],
    ],
  );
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

test("the history names results in the order of the screen, and what was opened", async () => {
  const { openedOf, screenOrder, shownOf, stamp } = await import("../src/lib/moments.ts");
  const other = moment({ start_ms: 60_000, end_ms: 70_000 });
  // the search lists a close-spelling result first; the screen puts it under its own heading, lower
  const hits = [hit("near", { all_words: false, near: ["lease"], fit: "near" }), hit("a"), hit("b", {}, [other]), hit("t", { start_ms: 0, end_ms: 0, in_title: true }), ...Array.from({ length: 12 }, (_, i) => hit(`x${i}`))];
  const ordered = screenOrder(hits);
  assert.deepEqual(ordered.slice(0, 3).map((h) => h.id), ["a", "b", "t"]);
  assert.equal(ordered.at(-1).id, "near");
  assert.equal(shownOf(ordered).length, 10);
  assert.deepEqual(shownOf(ordered)[1], { id: "b", start_ms: 1000, end_ms: 9000 });
  assert.deepEqual(shownOf(ordered)[2], { id: "t", start_ms: 0, end_ms: 0, in_title: true });
  const when = stamp(new Date("2026-12-22T10:00:05.678Z"));
  assert.equal(when, "2026-12-22T10:00:05Z");
  assert.deepEqual(openedOf(ordered, "b", other, true, when), { at: when, id: "b", start_ms: 60_000, end_ms: 70_000, rank: 1, moment: 1, played: true });
  assert.deepEqual(openedOf(ordered, "a", hits[1], false, when), { at: when, id: "a", start_ms: 1000, end_ms: 9000, rank: 0, moment: 0, played: false });
  assert.equal(openedOf(ordered, "gone", other, false, when), null);
});
