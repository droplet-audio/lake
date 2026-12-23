import assert from "node:assert/strict";
import { test } from "node:test";
import { keptOf, lengthText, pressOf, pressPlace } from "../src/lib/press.ts";

const words = (start, texts) => texts.map((text, i) => ({ start_ms: start + i * 500, end_ms: start + i * 500 + 400, text }));
const seg = (start_ms, texts, timed = true) => ({
  start_ms,
  end_ms: start_ms + texts.length * 500,
  text: texts.join(" "),
  speaker: null,
  words: timed ? words(start_ms, texts) : [],
});

test("only a Droplet clip a press made has a press", () => {
  const memory = (press_ms, duration_ms = 30_000) => ({ source: { kind: "droplet", press_ms }, duration_ms });
  assert.equal(pressOf(memory(29_200)), 29_200);
  assert.equal(pressOf(memory(0)), 0);
  assert.equal(pressOf(memory(undefined)), null);
  assert.equal(pressOf({ source: { kind: "file" }, duration_ms: 30_000 }), null);
  // a stamp past the end of the recording is not believed
  assert.equal(pressOf(memory(31_000)), null);
  // the length is not known yet
  assert.equal(pressOf(memory(31_000, 0)), 31_000);
});

test("a look-back save kept what came before, a recording went on", () => {
  assert.deepEqual(keptOf(29_200, 30_000), { before_ms: 29_200, after_ms: 0 });
  assert.deepEqual(keptOf(29_000, 159_000), { before_ms: 29_000, after_ms: 130_000 });
  // nothing kept from before: the press started it
  assert.deepEqual(keptOf(0, 42_000), { before_ms: 0, after_ms: 42_000 });
});

test("lengths read as they are said", () => {
  assert.equal(lengthText(29_200), "29 s");
  assert.equal(lengthText(29_600), "30 s");
  assert.equal(lengthText(130_000), "2 min 10 s");
  assert.equal(lengthText(300_000), "5 min");
  assert.equal(lengthText(3_900_000), "1 h 5 min");
  assert.equal(lengthText(7_200_000), "2 h");
});

test("the press is marked before the first word said after it", () => {
  const t = { segments: [seg(0, ["so", "that", "is", "it"]), seg(5000, ["tell", "it", "again"])] };
  assert.equal(pressPlace(t, null), null);
  assert.equal(pressPlace(null, 1000), null);
  assert.equal(pressPlace({ segments: [] }, 1000), null);
  // in the middle of a sentence
  assert.deepEqual(pressPlace(t, 900), { segment: 0, word: 2 });
  // in the pause between two sentences
  assert.deepEqual(pressPlace(t, 3000), { segment: 1, word: 0 });
  // nothing kept from before
  assert.deepEqual(pressPlace(t, 0), { segment: 0, word: 0 });
  // a look-back save: all of it was said before the press
  assert.deepEqual(pressPlace(t, 29_200), { segment: 1, word: 3 });
  // sentences without word times are judged by where they start
  const plain = { segments: [seg(0, ["so", "that", "is", "it"], false), seg(5000, ["tell", "it", "again"], false)] };
  assert.deepEqual(pressPlace(plain, 900), { segment: 1, word: 0 });
  assert.deepEqual(pressPlace(plain, 29_200), { segment: 1, word: 1 });
});
