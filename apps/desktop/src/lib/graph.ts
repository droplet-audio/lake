// The map: you in the middle, the people you talk with around you, and the
// topics (a memory's tags) around them. Positions are worked out here, with no
// physics, so the same library always draws the same map.

export interface GraphMemory {
  id: string;
  people: string[];
  tags: string[];
}

export interface GraphNode {
  id: string;
  kind: "me" | "person" | "topic";
  label: string;
  /** Memories it appears in, newest first as given. */
  memoryIds: string[];
  /** -1..1 on both axes, you at 0,0. */
  x: number;
  y: number;
}

export interface GraphEdge {
  from: string;
  to: string;
  /** Memories the two share. */
  weight: number;
}

export interface Graph {
  nodes: GraphNode[];
  edges: GraphEdge[];
}

export const ME = "me";
const PERSON_RING = 0.46;
const TOPIC_RING = 0.88;

function tally(memories: GraphMemory[], pick: (m: GraphMemory) => string[], max: number): [string, string[]][] {
  const seen = new Map<string, string[]>();
  for (const m of memories) {
    for (const name of new Set(pick(m))) {
      const list = seen.get(name);
      if (list) list.push(m.id);
      else seen.set(name, [m.id]);
    }
  }
  return [...seen].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0])).slice(0, max);
}

/** Builds the map from memories: the `maxPeople` and `maxTopics` that come up most. */
export function buildGraph(memories: GraphMemory[], maxPeople = 8, maxTopics = 12): Graph {
  const people = tally(memories, (m) => m.people, maxPeople);
  const topics = tally(memories, (m) => m.tags, maxTopics);
  const nodes: GraphNode[] = [{ id: ME, kind: "me", label: "", memoryIds: memories.map((m) => m.id), x: 0, y: 0 }];
  const edges: GraphEdge[] = [];
  const byId = new Map(memories.map((m) => [m.id, m]));

  // People go round the inner ring, the one you talk with most at the top.
  const personAngle = new Map<string, number>();
  people.forEach(([name, ids], i) => {
    const a = -Math.PI / 2 + (i * 2 * Math.PI) / people.length;
    personAngle.set(name, a);
    nodes.push({ id: `p:${name}`, kind: "person", label: name, memoryIds: ids, x: PERSON_RING * Math.cos(a), y: PERSON_RING * Math.sin(a) });
    edges.push({ from: ME, to: `p:${name}`, weight: ids.length });
  });

  // A topic wants to sit near the people it came up with; one that came up
  // with nobody has no pull and takes whatever place is left.
  const placed = topics.map(([tag, ids]) => {
    const withPeople = new Map<string, number>();
    let alone = 0;
    for (const id of ids) {
      const shown = byId.get(id)!.people.filter((p) => personAngle.has(p));
      if (shown.length === 0) alone++;
      for (const p of shown) withPeople.set(p, (withPeople.get(p) ?? 0) + 1);
    }
    let sx = 0;
    let sy = 0;
    for (const [p, n] of withPeople) {
      sx += n * Math.cos(personAngle.get(p)!);
      sy += n * Math.sin(personAngle.get(p)!);
    }
    const pull = withPeople.size > 0 && (sx !== 0 || sy !== 0) ? Math.atan2(sy, sx) : null;
    return { tag, ids, withPeople, alone, pull };
  });
  const order = [...placed].sort(
    (a, b) => (a.pull ?? Infinity) - (b.pull ?? Infinity) || b.ids.length - a.ids.length || a.tag.localeCompare(b.tag),
  );
  const step = (2 * Math.PI) / Math.max(1, order.length);
  // half a step off the people's angles, so a topic is not hidden behind a person's line
  const start = (order[0]?.pull ?? -Math.PI / 2) + (people.length > 0 ? step / 2 : 0);
  order.forEach((t, i) => {
    const a = start + i * step;
    const id = `t:${t.tag}`;
    nodes.push({ id, kind: "topic", label: t.tag, memoryIds: t.ids, x: TOPIC_RING * Math.cos(a), y: TOPIC_RING * Math.sin(a) });
    for (const [p, n] of t.withPeople) edges.push({ from: `p:${p}`, to: id, weight: n });
    if (t.alone > 0) edges.push({ from: ME, to: id, weight: t.alone });
  });
  return { nodes, edges };
}

/** The node the map opens on: the person or topic with the most memories. */
export function busiest(graph: Graph): string | null {
  let best: GraphNode | null = null;
  for (const n of graph.nodes) {
    if (n.kind !== "me" && (!best || n.memoryIds.length > best.memoryIds.length)) best = n;
  }
  return best?.id ?? null;
}
