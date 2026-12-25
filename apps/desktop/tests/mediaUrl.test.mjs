import assert from "node:assert/strict";
import { test } from "node:test";
import { mediaUrl, memoryUrl } from "../src/lib/mediaUrl.ts";

const base = "http://127.0.0.1:4321/secret";

test("a plain path follows the server's address", () => {
  assert.equal(mediaUrl(base, "/home/a/Lake/m/source.wav"), `${base}/home/a/Lake/m/source.wav`);
});

test("characters that mean something in a URL are escaped", () => {
  assert.equal(mediaUrl(base, "/tmp/lk 2#é%/a?b.wav"), `${base}/tmp/lk%202%23%C3%A9%25/a%3Fb.wav`);
});

test("the server reads back the path it was given", () => {
  const path = "/tmp/lk 2#é%/a?b&c=d.wav";
  assert.equal(decodeURIComponent(new URL(mediaUrl(base, path)).pathname), `/secret${path}`);
});

test("a protected recording has an address no file has", () => {
  const url = memoryUrl(base, "01JFZX3T9Q");
  assert.equal(url, `${base}.memory/01JFZX3T9Q`);
  // a file's address goes on with "/" after the server's own part
  assert.ok(!url.startsWith(mediaUrl(base, "/")));
  assert.equal(memoryUrl(base, "a/b?c"), `${base}.memory/a%2Fb%3Fc`);
});
