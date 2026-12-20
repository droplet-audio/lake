// Gesture map rules, mirrored from lake-device (gestures.rs) and the firmware
// (gesture_map.h), so the editor can explain problems as you build a rule.
// The host and the device check again before anything is stored.
import type { Gesture, GestureEffect, GestureMap, GestureRule, GestureWhen, LightColour, LightLength } from "../api/types";
import { strings } from "../strings";

export const EFFECTS: GestureEffect[] = [
  "clip",
  "start",
  "stop",
  "toggle",
  "preroll_on",
  "preroll_off",
  "preroll_toggle",
];
const RECORDING: GestureEffect[] = ["start", "stop", "toggle"];
const PREROLL: GestureEffect[] = ["preroll_on", "preroll_off", "preroll_toggle"];

export const LIGHT_COLOURS: LightColour[] = ["battery", "red", "orange", "yellow", "green", "cyan", "blue", "purple", "pink", "white"];
export const LIGHT_LENGTHS: LightLength[] = ["short", "medium", "long", "glow"];
/** Swatch colours for the editor (the battery colour shows as green). */
export const SWATCH: Record<LightColour, string> = {
  battery: "conic-gradient(#3fb950 0 33%, #e3b341 0 66%, #f85149 0)",
  red: "#f04438",
  orange: "#f79009",
  yellow: "#facc15",
  green: "#22c55e",
  cyan: "#22d3ee",
  blue: "#3b82f6",
  purple: "#a855f7",
  pink: "#f472b6",
  white: "#f5f5f5",
};

/** The firmware's own limits when the device does not say (it always does). */
export type Limits = Omit<GestureMap, "rules" | "power_off_tenths">;
export const DEFAULT_LIMITS: Limits = {
  max_rules: 5,
  max_clicks: 8,
  hold_min_tenths: 11,
  power_off_min_tenths: 30,
  power_off_max_tenths: 60,
  countdown_tenths: 15,
};
export const DEFAULT_POWER_OFF = 40;

/** Longest hold a rule may use: one step below the countdown (5 bits on the device). */
export function holdMax(powerOff: number, limits: Limits = DEFAULT_LIMITS): number {
  return Math.min(31, powerOff - limits.countdown_tenths - 1);
}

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
  powerOff: number;
  rules: () => GestureRule[];
}

export const PRESETS: Preset[] = [
  { id: "default", powerOff: DEFAULT_POWER_OFF, rules: defaultRules },
  {
    // single click = just clip, double click = clip AND keep recording
    id: "clipFirst",
    powerOff: DEFAULT_POWER_OFF,
    rules: () => [
      { gesture: { kind: "click", count: 1 }, when: "idle", effects: ["clip"], light: { colour: "green", blinks: 1, length: "medium" } },
      { gesture: { kind: "click", count: 1 }, when: "recording", effects: ["stop"], light: { colour: "red", blinks: 1, length: "medium" } },
      { gesture: { kind: "click", count: 2 }, when: "idle", effects: ["clip", "start"], light: { colour: "blue", blinks: 2, length: "short" } },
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

/** A rule's effects as one choice per kind: the editor shows one row each. */
export type RecChoice = "none" | "start" | "stop" | "toggle";
export type PrerollChoice = "none" | "preroll_on" | "preroll_off" | "preroll_toggle";
export interface EffectParts {
  clip: boolean;
  rec: RecChoice;
  preroll: PrerollChoice;
}

export function splitEffects(effects: GestureEffect[]): EffectParts {
  const pick = <T extends string>(group: GestureEffect[]) => (effects.find((e) => group.includes(e)) ?? "none") as T;
  return {
    clip: effects.includes("clip"),
    rec: pick<RecChoice>(RECORDING),
    preroll: pick<PrerollChoice>(PREROLL),
  };
}

export function joinEffects(p: EffectParts): GestureEffect[] {
  const out: GestureEffect[] = [];
  if (p.clip) out.push("clip");
  if (p.rec !== "none") out.push(p.rec);
  if (p.preroll !== "none") out.push(p.preroll);
  return sortEffects(out);
}

const WHEN_ORDER: GestureWhen[] = ["always", "idle", "recording"];

/** Clicks by count, then holds by length, then any time / not recording / recording. */
export function compareRules(a: GestureRule, b: GestureRule): number {
  const key = (g: Gesture) => (g.kind === "click" ? g.count : 100 + g.tenths);
  return key(a.gesture) - key(b.gesture) || WHEN_ORDER.indexOf(a.when) - WHEN_ORDER.indexOf(b.when);
}

export function sortRules(rules: GestureRule[]): GestureRule[] {
  return [...rules].sort(compareRules);
}

/** "Save the last 30 s, keep recording, blink once": the Does column. */
export function describeEffects(effects: GestureEffect[], prerollS: number | null): string {
  const d = strings.droplet;
  const fx = sortEffects(effects);
  const parts: string[] = [];
  if (fx.includes("clip") && fx.includes("start")) parts.push(d.clipAndRecordPhrase(prerollS));
  else if (fx.includes("clip")) parts.push(d.clipPhrase(prerollS));
  for (const e of fx) if (e !== "clip" && !(e === "start" && fx.includes("clip"))) parts.push(d.effectPhrase[e]);
  if (!parts.length) return "";
  const text = parts.join(", ");
  return text[0].toUpperCase() + text.slice(1);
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
export function problems(rules: GestureRule[], powerOff: number, limits: Limits = DEFAULT_LIMITS): (string | null)[] {
  const p = strings.droplet.problems;
  const max = holdMax(powerOff, limits);
  return rules.map((r, i) => {
    if (r.gesture.kind === "click" && (r.gesture.count < 1 || r.gesture.count > limits.max_clicks)) return p.clicks(limits.max_clicks);
    if (r.gesture.kind === "hold" && (r.gesture.tenths < limits.hold_min_tenths || r.gesture.tenths > max))
      return p.hold(formatSeconds(limits.hold_min_tenths), formatSeconds(max));
    if (r.effects.length === 0 && !r.light) return p.noEffect;
    for (let k = 0; k < r.effects.length; k++) if (!canAdd(r.effects.slice(0, k), r.effects[k])) return p.clash;
    const clash = rules.some((o, j) => j !== i && sameGesture(o.gesture, r.gesture) && overlaps(o.when, r.when));
    if (clash) return p.duplicate(gestureName(r.gesture));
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
  if (r.light) parts.push(d.lightPhrase(r.light));
  const body = parts.length ? parts.join(d.then) : d.effectPhrase.nothing;
  return `${gestureName(r.gesture)}${when}: ${body}.`;
}

export function powerOffProblem(powerOff: number, limits: Limits = DEFAULT_LIMITS): string | null {
  return powerOff < limits.power_off_min_tenths || powerOff > limits.power_off_max_tenths
    ? strings.droplet.problems.powerOff(formatSeconds(limits.power_off_min_tenths), formatSeconds(limits.power_off_max_tenths))
    : null;
}

export function sameRules(a: GestureRule[], b: GestureRule[]): boolean {
  const norm = (rs: GestureRule[]) =>
    JSON.stringify(rs.map((r) => ({ gesture: r.gesture, when: r.when, effects: sortEffects(r.effects), light: r.light ?? null })));
  return norm(a) === norm(b);
}
