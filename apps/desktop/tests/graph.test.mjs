import assert from "node:assert/strict";
import { test } from "node:test";
import { ME, buildGraph, busiest } from "../src/lib/graph.ts";

const memories = [
  { id: "1", people: ["Anna", "Tom"], tags: ["rev-a3", "case"] },
  { id: "2", people: ["Tom"], tags: ["case", "hiring"] },
  { id: "3", people: [], tags: ["case", "errands"] },
  { id: "4", people: ["Tom"], tags: [] },
];

test("the map has you, the people and the topics, each with its memories", () => {
  const g = buildGraph(memories);
  const node = (id) => g.nodes.find((n) => n.id === id);
  assert.deepEqual(node(ME).memoryIds, ["1", "2", "3", "4"]);
  assert.deepEqual(node("p:Tom").memoryIds, ["1", "2", "4"]);
  assert.deepEqual(node("p:Anna").memoryIds, ["1"]);
  assert.deepEqual(node("t:case").memoryIds, ["1", "2", "3"]);
  assert.equal(g.nodes.filter((n) => n.kind === "topic").length, 4);
});

test("lines join you to people, people to the topics they came up with, and you to topics you had alone", () => {
  const g = buildGraph(memories);
  const edge = (from, to) => g.edges.find((e) => e.from === from && e.to === to)?.weight;
  assert.equal(edge(ME, "p:Tom"), 3);
  assert.equal(edge("p:Tom", "t:case"), 2);
  assert.equal(edge("p:Anna", "t:case"), 1);
  assert.equal(edge(ME, "t:case"), 1); // memory 3 had nobody in it
  assert.equal(edge(ME, "t:errands"), 1);
  assert.equal(edge(ME, "t:hiring"), undefined);
});

test("every node is inside the frame and no two share a place", () => {
  const g = buildGraph(memories);
  const seen = new Set();
  for (const n of g.nodes) {
    assert.ok(Math.abs(n.x) <= 1 && Math.abs(n.y) <= 1, `${n.id} is outside`);
    const at = `${n.x.toFixed(3)},${n.y.toFixed(3)}`;
    assert.ok(!seen.has(at), `${n.id} sits on another node`);
    seen.add(at);
  }
});

test("only the busiest people and topics are drawn, and the map opens on the busiest of all", () => {
  const g = buildGraph(memories, 1, 2);
  assert.deepEqual(g.nodes.filter((n) => n.kind === "person").map((n) => n.label), ["Tom"]);
  assert.deepEqual(g.nodes.filter((n) => n.kind === "topic").map((n) => n.label).sort(), ["case", "errands"]);
  // Anna is not drawn, so no line may point at her
  assert.ok(g.edges.every((e) => e.from !== "p:Anna" && e.to !== "p:Anna"));
  assert.ok(["p:Tom", "t:case"].includes(busiest(g)));
  assert.equal(busiest(buildGraph([])), null);
});
