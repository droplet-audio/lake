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
  ...over,
});
const hit = (id, over = {}, more = []) => ({ id, rank: 0, more, ...moment(over) });

test("results go under the strongest reason they fit", () => {
  assert.equal(fitOf(moment()), "words");
  assert.equal(fitOf(moment({ near: ["lease"] })), "near");
  assert.equal(fitOf(moment({ all_words: false })), "some");
  assert.equal(fitOf(moment({ all_words: false, near: ["lease"] })), "some");
  assert.equal(fitOf(moment({ by_meaning: true, all_words: false })), "meaning");
});

test("groups keep the search's order and leave empty headings out", () => {
  const groups = groupHits([hit("a", { by_meaning: true, all_words: false }), hit("b"), hit("c", { near: ["x"] }), hit("d")]);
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

test("the history names the first ten results and the one that was opened", async () => {
  const { openedOf, shownOf } = await import("../src/lib/moments.ts");
  const other = moment({ start_ms: 60_000, end_ms: 70_000 });
  const hits = [hit("a"), hit("b", {}, [other]), ...Array.from({ length: 12 }, (_, i) => hit(`x${i}`))];
  assert.equal(shownOf(hits).length, 10);
  assert.deepEqual(shownOf(hits)[1], { id: "b", start_ms: 1000 });
  assert.deepEqual(openedOf(hits, hits[1], other, true), { id: "b", start_ms: 60_000, end_ms: 70_000, rank: 1, moment: 1, played: true });
  assert.deepEqual(openedOf(hits, hits[0], hits[0], false), { id: "a", start_ms: 1000, end_ms: 9000, rank: 0, moment: 0, played: false });
});
