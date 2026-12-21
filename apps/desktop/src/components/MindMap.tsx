import { useMemo, useState } from "react";
import type { MemorySummary } from "../api/types";
import { formatDuration, formatRelative, listJoin } from "../lib/format";
import { ME, buildGraph, busiest, type GraphNode } from "../lib/graph";
import { clampSide, DEFAULT_LAYOUT, SIDE_MAX, SIDE_MIN } from "../lib/layout";
import { strings } from "../strings";
import { Divider } from "./Divider";

type Range = "month" | "year" | "all";
const DAYS: Record<Range, number> = { month: 31, year: 366, all: Infinity };
/** How much of the frame the rings may use, so a node's box stays inside it. */
const SPREAD = 0.4;

interface Props {
  memories: MemorySummary[];
  sideWidth: number;
  onSideWidth: (px: number) => void;
  onOpen: (id: string) => void;
}

const at = (v: number) => `${50 + v * SPREAD * 100}%`;

/**
 * You in the middle, the people you talk with around you and the topics around
 * them. Picking one lists its memories beside the map.
 */
export function MindMap({ memories, sideWidth, onSideWidth, onOpen }: Props) {
  const t = strings.map;
  const [range, setRange] = useState<Range>("all");
  const [picked, setPicked] = useState<string | null>(null);

  // "this month" is counted back from when the map was opened
  const [now] = useState(() => Date.now());
  const shown = useMemo(() => {
    const since = now - DAYS[range] * 86_400_000;
    return memories.filter((m) => m.status === "done" && new Date(m.when).getTime() >= since);
  }, [memories, range, now]);
  const graph = useMemo(() => buildGraph(shown), [shown]);
  const byId = useMemo(() => new Map(shown.map((m) => [m.id, m])), [shown]);
  const nodes = useMemo(() => new Map(graph.nodes.map((n) => [n.id, n])), [graph]);

  // The pick survives a change of range only while its node is still on the map.
  const selectedId = picked && nodes.has(picked) ? picked : busiest(graph);
  const selected: GraphNode | null = selectedId ? (nodes.get(selectedId) ?? null) : null;
  const name = (n: GraphNode) => (n.kind === "me" ? t.you : n.label);
  const list = selected ? selected.memoryIds.map((id) => byId.get(id)).filter((m): m is MemorySummary => !!m) : [];
  const oldest = list.at(-1);
  const others = selected
    ? [...new Set(list.flatMap((m) => m.people))].filter((p) => !(selected.kind === "person" && p === selected.label))
    : [];

  return (
    <div className="map">
      <section className="map__canvas" aria-label={strings.rail.map}>
        <header className="map__header">
          <div className="wordmark">{strings.wordmark}</div>
          <div className="map__ranges" role="group" aria-label={t.rangeLabel}>
            {(["month", "year", "all"] as const).map((r) => (
              <button
                key={r}
                type="button"
                className={`rangebtn${range === r ? " rangebtn--on" : ""}`}
                aria-pressed={range === r}
                onClick={() => setRange(r)}
              >
                {t.range[r]}
              </button>
            ))}
          </div>
        </header>
        {graph.nodes.length <= 1 ? (
          <p className="map__empty">{t.empty}</p>
        ) : (
          <div className="map__stage">
            <svg className="map__lines" viewBox="-1 -1 2 2" preserveAspectRatio="none" aria-hidden="true">
              {graph.edges.map((e) => {
                const a = nodes.get(e.from)!;
                const b = nodes.get(e.to)!;
                const on = selectedId !== null && (e.from === selectedId || e.to === selectedId);
                return (
                  <line
                    key={`${e.from}>${e.to}`}
                    className={on ? "map__line map__line--on" : "map__line"}
                    x1={a.x * SPREAD * 2}
                    y1={a.y * SPREAD * 2}
                    x2={b.x * SPREAD * 2}
                    y2={b.y * SPREAD * 2}
                  />
                );
              })}
            </svg>
            {graph.nodes.map((n) => (
              <button
                key={n.id}
                type="button"
                className={`mapnode mapnode--${n.kind}${n.id === selectedId ? " mapnode--on" : ""}`}
                style={{ left: at(n.x), top: at(n.y) }}
                aria-pressed={n.id === selectedId}
                onClick={() => setPicked(n.id)}
              >
                <span className="mapnode__name">{name(n)}</span>
                {n.id !== ME && <span className="mapnode__count">{t.memories(n.memoryIds.length)}</span>}
              </button>
            ))}
          </div>
        )}
      </section>
      <Divider
        label={t.resizeSide}
        value={sideWidth}
        min={SIDE_MIN}
        max={SIDE_MAX}
        clamp={clampSide}
        onChange={onSideWidth}
        onReset={() => onSideWidth(DEFAULT_LAYOUT.side)}
        flip
      />
      <aside className="map__side" style={{ width: sideWidth }} aria-label={selected ? name(selected) : t.nothingPicked}>
        {selected ? (
          <>
            <h1 className="map__title">{name(selected)}</h1>
            <p className="map__about">
              {oldest ? t.about(list.length, formatRelative(oldest.when)) : t.memories(0)}
              {others.length > 0 && ` ${t.mostlyWith(listJoin(others.slice(0, 3)))}`}
            </p>
            <h2 className="section__heading">{t.memoriesHeading}</h2>
            <ul className="map__memories">
              {list.map((m) => (
                <li key={m.id}>
                  <button type="button" className="map__memory" onClick={() => onOpen(m.id)}>
                    <span className="map__memory-title ellipsis">{m.title}</span>
                    <span className="map__memory-meta ellipsis">
                      {[formatRelative(m.when), formatDuration(m.duration_ms), listJoin(m.people)].filter(Boolean).join(" · ")}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </>
        ) : (
          <p className="map__about">{t.nothingPicked}</p>
        )}
      </aside>
    </div>
  );
}
