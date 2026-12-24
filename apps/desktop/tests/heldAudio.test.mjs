import assert from "node:assert/strict";
import { test } from "node:test";
import { holdInMemory } from "../src/lib/heldAudio.ts";

test("audio the player could not load from its address is fetched and played from memory", async () => {
  const wav = new Uint8Array([82, 73, 70, 70, 1, 2, 3, 4]);
  const asked = [];
  const url = await holdInMemory("asset://localhost/%2FLake%2Fa.wav", async (src) => {
    asked.push(src);
    return new Response(wav, { headers: { "content-type": "audio/wav" } });
  });
  try {
    assert.deepEqual(asked, ["asset://localhost/%2FLake%2Fa.wav"]);
    // what the player is given is the same bytes, still marked as audio
    assert.match(url, /^blob:/);
    const held = await (await fetch(url)).blob();
    assert.equal(held.type, "audio/wav");
    assert.deepEqual(new Uint8Array(await held.arrayBuffer()), wav);
  } finally {
    URL.revokeObjectURL(url);
  }
});

test("a file the window cannot fetch stays unavailable", async () => {
  await assert.rejects(holdInMemory("asset://localhost/gone.wav", async () => new Response(null, { status: 404 })));
  await assert.rejects(
    holdInMemory("asset://localhost/gone.wav", async () => {
      throw new TypeError("Load failed");
    }),
  );
});
