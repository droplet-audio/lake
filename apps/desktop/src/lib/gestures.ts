// Gesture map rules, mirrored from lake-device (gestures.rs) and the firmware
// (gesture_map.h), so the editor can explain problems as you build a rule.
// The host and the device check again before anything is stored.
import type { Gesture, GestureEffect, GestureMap, GestureRule, GestureWhen } from "../api/types";
import { strings } from "../strings";

export const EFFECTS: GestureEffect[] = ["clip", "start", "stop", "toggle", "preroll_on", "preroll_off", "preroll_toggle"];
const RECORDING: GestureEffect[] = ["start", "stop", "toggle"];
const PREROLL: GestureEffect[] = ["preroll_on", "preroll_off", "preroll_toggle"];

/** The firmware's own limits when the device does not say (it always does). */
export const DEFAULT_LIMITS: Omit<GestureMap, "rules"> = {
  max_rules: 8,
  max_clicks: 8,
  hold_min_tenths: 11,
  hold_max_tenths: 24,
  power_off_tenths: 40,
};

export function defaultRules(): GestureRule[] {
  return [
    { gesture: { kind: "click", count: 1 }, when: "always", effects: ["toggle"] },
    { gesture: { kind: "click", count: 2 }, when: "idle", effects: ["clip"] },
    { gesture: { kind: "click", count: 2 }, when: "recording", effects: ["stop"] },
    { gesture: { kind: "hold", tenths: 12 }, when: "always", effects: ["preroll_toggle"] },
  ];
}

export interface Preset {
  id: string;
  rules: () => GestureRule[];
}

export const PRESETS: Preset[] = [
  { id: "default", rules: defaultRules },
  {
    // single click = just clip, double click = clip AND keep recording
    id: "clipFirst",
    rules: () => [
      { gesture: { kind: "click", count: 1 }, when: "idle", effects: ["clip"] },
      { gesture: { kind: "click", count: 1 }, when: "recording", effects: ["stop"] },
      { gesture: { kind: "click", count: 2 }, when: "idle", effects: ["clip", "start"] },
      { gesture: { kind: "hold", tenths: 12 }, when: "always", effects: ["preroll_toggle"] },
    ],
  },
];

/** The order the device runs them in: recording first, then preroll. */
export function sortEffects(effects: GestureEffect[]): GestureEffect[] {
  return [...effects].sort((a, b) => EFFECTS.indexOf(a) - EFFECTS.indexOf(b));
}

function sameGesture(a: Gesture, b: Gesture): boolean {
  return a.kind === b.kind && (a.kind === "click" ? a.count === (b as typeof a).count : a.tenths === (b as typeof a).tenths);
}

function overlaps(a: GestureWhen, b: GestureWhen): boolean {
  return a === "always" || b === "always" || a === b;
}

/** Whether `e` can join a rule that already does `effects`. */
export function canAdd(effects: GestureEffect[], e: GestureEffect): boolean {
  if (effects.includes(e)) return false;
  if (RECORDING.includes(e) && effects.some((x) => RECORDING.includes(x))) return false;
  if (PREROLL.includes(e) && effects.some((x) => PREROLL.includes(x))) return false;
  const withClip = e === "clip" ? effects : effects.includes("clip") ? [e] : [];
  if (withClip.some((x) => x === "stop" || x === "toggle")) return false;
  return true;
}

/** One message per rule that the device would refuse (null = fine). */
export function problems(rules: GestureRule[], limits = DEFAULT_LIMITS): (string | null)[] {
  const p = strings.droplet.problems;
  return rules.map((r, i) => {
    if (r.gesture.kind === "click" && (r.gesture.count < 1 || r.gesture.count > limits.max_clicks)) return p.clicks(limits.max_clicks);
    if (r.gesture.kind === "hold" && (r.gesture.tenths < limits.hold_min_tenths || r.gesture.tenths > limits.hold_max_tenths))
      return p.hold(limits.hold_min_tenths / 10, limits.hold_max_tenths / 10);
    if (r.effects.length === 0) return p.noEffect;
    for (let k = 0; k < r.effects.length; k++) if (!canAdd(r.effects.slice(0, k), r.effects[k])) return p.clash;
    const j = rules.slice(0, i).findIndex((o) => sameGesture(o.gesture, r.gesture) && overlaps(o.when, r.when));
    if (j >= 0) return p.duplicate(gestureName(r.gesture), j + 1);
    return null;
  });
}

export function gestureName(g: Gesture): string {
  const d = strings.droplet;
  return g.kind === "click" ? d.clickName(g.count) : d.holdName(formatSeconds(g.tenths));
}

export function formatSeconds(tenths: number): string {
  return (tenths / 10).toFixed(1);
}

/** "Double click while recording: save the last 30 s and keep recording." */
export function describeRule(r: GestureRule, prerollS: number | null): string {
  const d = strings.droplet;
  const when = r.when === "always" ? "" : ` ${d.whenPhrase[r.when]}`;
  const fx = sortEffects(r.effects);
  const parts: string[] = [];
  if (fx.includes("clip") && fx.includes("start")) parts.push(d.clipAndRecordPhrase(prerollS));
  else if (fx.includes("clip")) parts.push(d.clipPhrase(prerollS));
  for (const e of fx) if (e !== "clip" && !(e === "start" && fx.includes("clip"))) parts.push(d.effectPhrase[e]);
  const body = parts.length ? parts.join(d.then) : d.effectPhrase.nothing;
  return `${gestureName(r.gesture)}${when}: ${body}.`;
}

export function sameRules(a: GestureRule[], b: GestureRule[]): boolean {
  const norm = (rs: GestureRule[]) => JSON.stringify(rs.map((r) => ({ ...r, effects: sortEffects(r.effects) })));
  return norm(a) === norm(b);
}
