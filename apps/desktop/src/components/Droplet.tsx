import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceState, GestureEffect, GestureMap, GestureRule, GestureWhen, LakeApi } from "../api/types";
import { errorMessage } from "../lib/format";
import {
  canAdd,
  DEFAULT_LIMITS,
  DEFAULT_POWER_OFF,
  describeRule,
  EFFECTS,
  formatSeconds,
  holdMax,
  type Limits,
  powerOffProblem,
  PRESETS,
  problems,
  sameRules,
  sortEffects,
} from "../lib/gestures";
import { strings } from "../strings";
import { CloseIcon } from "./Icons";

const POLL_MS = 3000;
const s = strings.droplet;

/** The Droplet tab: device status, the button's gesture map, firmware. */
export function Droplet({ api, onConnected }: { api: LakeApi; onConnected?: (connected: boolean) => void }) {
  const [state, setState] = useState<DeviceState | null>(null);
  const [checking, setChecking] = useState(false);
  const busy = useRef(false);

  const check = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    setChecking(true);
    try {
      setState(await api.deviceState());
    } catch (e) {
      setState({ connected: false, hello: null, status: null, gestures: null, gestures_error: null, error: errorMessage(e) });
    } finally {
      busy.current = false;
      setChecking(false);
    }
  }, [api]);

  // Polls only while the tab is open, and lets go of the USB interface on the
  // way out so other tools (droplet_sync.py) can claim it.
  useEffect(() => {
    const first = window.setTimeout(() => void check(), 0);
    const t = window.setInterval(() => void check(), POLL_MS);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(t);
      api.deviceRelease().catch(() => undefined);
    };
  }, [api, check]);

  useEffect(() => {
    if (state) onConnected?.(state.connected);
  }, [state, onConnected]);

  const connected = state?.connected ?? false;

  return (
    <div className="settings droplet">
      <header className="settings__header">
        <h1>{s.title}</h1>
        {state && (
          <span className={`droplet__pill${connected ? " droplet__pill--on" : ""}`} role="status">
            <span className="droplet__dot" aria-hidden />
            {connected ? s.connected : s.notConnected}
          </span>
        )}
        {state?.hello && <span className="field__hint">{s.firmwareVersion(state.hello.firmware)}</span>}
      </header>

      {state && !connected && (
        <section className="panel droplet__plug">
          <p className="droplet__plug-title">{state.error ? s.trouble(state.error) : s.plugIn}</p>
          <p className="field__hint">{s.plugInHint}</p>
          <div>
            <button type="button" className="btn btn--small" disabled={checking} onClick={() => void check()}>
              {s.checkAgain}
            </button>
          </div>
        </section>
      )}

      {connected && state && <DevicePanel state={state} />}
      {connected && state && (
        <ButtonPanel
          api={api}
          map={state.gestures}
          unsupported={state.gestures_error}
          prerollS={state.status?.preroll_s ?? null}
          onSaved={(m) => setState((st) => (st ? { ...st, gestures: m } : st))}
        />
      )}
      {connected && state?.hello && (
        <section className="panel" aria-label={s.firmware.title}>
          <h2 className="panel__title">{s.firmware.title}</h2>
          <div className="field">
            <span>{s.firmware.version}</span>
            <span className="field__value">{state.hello.firmware}</span>
          </div>
          <div className="field">
            <span>{s.firmware.update}</span>
            <span className="field__value field__value--wrap">{s.firmware.updateValue}</span>
          </div>
        </section>
      )}
    </div>
  );
}

function DevicePanel({ state }: { state: DeviceState }) {
  const st = state.status;
  const d = s.device;
  if (!st || !state.hello) return null;
  return (
    <section className="panel" aria-label={d.title}>
      <h2 className="panel__title">{d.title}</h2>
      <div className="field">
        <span>{d.battery}</span>
        <span className="field__value">{d.batteryValue(st.battery_mv, st.battery_color, st.charging)}</span>
      </div>
      <div className="field">
        <span>{d.recording}</span>
        <span className="field__value">{st.error ? d.errorState : st.recording ? d.recordingNow : d.idle}</span>
      </div>
      <div className="field">
        <span>{d.preroll}</span>
        <span className="field__value">{d.prerollValue(st.preroll_on, st.preroll_s)}</span>
      </div>
      <div className="field">
        <span>{d.storage}</span>
        <span className="field__value">{d.storageValue(st.free_s, state.hello.clips)}</span>
      </div>
    </section>
  );
}

interface ButtonPanelProps {
  api: LakeApi;
  map: GestureMap | null;
  unsupported: string | null;
  prerollS: number | null;
  onSaved: (m: GestureMap) => void;
}

function ButtonPanel({ api, map, unsupported, prerollS, onSaved }: ButtonPanelProps) {
  const b = s.button;
  const deviceRules = map?.rules ?? null;
  const deviceOff = map?.power_off_tenths ?? DEFAULT_POWER_OFF;
  const limits: Limits = map ?? DEFAULT_LIMITS;
  const [draft, setDraft] = useState<GestureRule[] | null>(deviceRules);
  const [seen, setSeen] = useState<GestureRule[] | null>(deviceRules);
  const [off, setOff] = useState(deviceOff);
  const [seenOff, setSeenOff] = useState(deviceOff);
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState(0);
  const [saveError, setSaveError] = useState<string | null>(null);

  // A changed map on the device replaces the draft only while nothing is edited.
  if (deviceRules && (!seen || !sameRules(deviceRules, seen) || deviceOff !== seenOff)) {
    if (!draft || !seen || (sameRules(draft, seen) && off === seenOff)) {
      setDraft(deviceRules);
      setOff(deviceOff);
    }
    setSeen(deviceRules);
    setSeenOff(deviceOff);
  }

  useEffect(() => {
    if (!savedAt) return;
    const t = window.setTimeout(() => setSavedAt(0), 2000);
    return () => window.clearTimeout(t);
  }, [savedAt]);

  if (!map || !draft) {
    return (
      <section className="panel" aria-label={b.title}>
        <h2 className="panel__title">{b.title}</h2>
        <p className="panel__hint droplet__pad">{unsupported ? `${b.unsupported} (${unsupported})` : b.unsupported}</p>
      </section>
    );
  }

  const issues = problems(draft, off, limits);
  const offIssue = powerOffProblem(off, limits);
  const valid = issues.every((p) => p === null) && !offIssue;
  const dirty = !sameRules(draft, map.rules) || off !== map.power_off_tenths;
  const preset = PRESETS.find((p) => sameRules(p.rules(), draft) && p.powerOff === off)?.id ?? "custom";

  const edit = (next: GestureRule[], nextOff = off) => {
    setDraft(next);
    setOff(nextOff);
    setSaveError(null);
  };
  const update = (i: number, r: GestureRule) => edit(draft.map((x, j) => (j === i ? r : x)));

  const save = async () => {
    setSaving(true);
    setSaveError(null);
    try {
      const m = await api.setGestures(
        off,
        draft.map((r) => ({ ...r, effects: sortEffects(r.effects) })),
      );
      setDraft(m.rules);
      setSeen(m.rules);
      setOff(m.power_off_tenths);
      setSeenOff(m.power_off_tenths);
      onSaved(m);
      setSavedAt(Date.now());
    } catch (e) {
      setSaveError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  const addRule = () => {
    const used = new Set(draft.filter((r) => r.gesture.kind === "click").map((r) => (r.gesture.kind === "click" ? r.gesture.count : 0)));
    let n = 1;
    while (used.has(n) && n < limits.max_clicks) n++;
    edit([...draft, { gesture: { kind: "click", count: n }, when: "always", effects: [] }]);
  };

  return (
    <section className="panel" aria-label={b.title}>
      <h2 className="panel__title">{b.title}</h2>
      <p className="panel__hint">{b.hint}</p>
      <ol className="rules">
        {draft.map((r, i) => (
          <RuleRow
            key={i}
            index={i}
            rule={r}
            limits={limits}
            holdMax={holdMax(off, limits)}
            problem={issues[i]}
            prerollS={prerollS}
            onChange={(next) => update(i, next)}
            onRemove={() => edit(draft.filter((_, j) => j !== i))}
          />
        ))}
        {draft.length === 0 && <li className="rules__empty">{b.empty}</li>}
        <li className={`rule rule--fixed${offIssue ? " rule--bad" : ""}`} aria-label={b.offEffect}>
          <div className="rule__blocks">
            <span className="block block--when">
              <span className="block__label">{b.when}</span>
              <span className="block__static">{b.hold}</span>
              <span className="stepper">
                <button
                  type="button"
                  className="stepper__btn"
                  aria-label={b.shorter}
                  disabled={off <= limits.power_off_min_tenths}
                  onClick={() => edit(draft, Math.max(limits.power_off_min_tenths, off - 5))}
                >
                  −
                </button>
                <span className="stepper__value">{b.seconds(formatSeconds(off))}</span>
                <button
                  type="button"
                  className="stepper__btn"
                  aria-label={b.longer}
                  disabled={off >= limits.power_off_max_tenths}
                  onClick={() => edit(draft, Math.min(limits.power_off_max_tenths, off + 5))}
                >
                  +
                </button>
              </span>
            </span>
            <span className="block block--do">
              <span className="block__label">{b.do}</span>
              <span className="effect">
                <span className="effect__name effect__name--fixed">{b.offEffect}</span>
              </span>
            </span>
          </div>
          <span className="rule__lock">{b.offLock}</span>
          <p className={`rule__say${offIssue ? " rule__say--bad" : ""}`}>
            {offIssue ?? b.offSay(formatSeconds(off), formatSeconds(off - limits.countdown_tenths))}
          </p>
        </li>
      </ol>
      <div className="panel__footer droplet__footer">
        <label className="droplet__preset">
          <span className="field__hint">{b.preset}</span>
          <select
            className="select"
            value={preset}
            onChange={(e) => {
              const p = PRESETS.find((x) => x.id === e.target.value);
              if (p) edit(p.rules(), p.powerOff);
            }}
          >
            {PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {b.presets[p.id]}
              </option>
            ))}
            {preset === "custom" && <option value="custom">{b.presets.custom}</option>}
          </select>
        </label>
        <button
          type="button"
          className="btn btn--small"
          disabled={draft.length >= limits.max_rules}
          title={draft.length >= limits.max_rules ? b.full(limits.max_rules) : undefined}
          onClick={addRule}
        >
          {b.addRule}
        </button>
        <span className="droplet__spacer" />
        {savedAt > 0 && !dirty && (
          <span className="settings__saved" role="status">
            {b.saved}
          </span>
        )}
        {saveError && (
          <span className="droplet__error" role="alert">
            {saveError}
          </span>
        )}
        <button type="button" className="btn btn--small btn--quiet" disabled={!dirty || saving} onClick={() => edit(map.rules, map.power_off_tenths)}>
          {b.reset}
        </button>
        <button type="button" className="btn btn--small btn--primary" disabled={!dirty || !valid || saving} onClick={() => void save()}>
          {saving ? b.saving : b.save}
        </button>
      </div>
    </section>
  );
}

interface RuleRowProps {
  index: number;
  rule: GestureRule;
  limits: Limits;
  holdMax: number;
  problem: string | null;
  prerollS: number | null;
  onChange: (r: GestureRule) => void;
  onRemove: () => void;
}

function RuleRow({ index, rule, limits, holdMax: hMax, problem, prerollS, onChange, onRemove }: RuleRowProps) {
  const b = s.button;
  const g = rule.gesture;
  const step = (delta: number) => {
    if (g.kind === "click") {
      onChange({ ...rule, gesture: { kind: "click", count: Math.min(limits.max_clicks, Math.max(1, g.count + delta)) } });
    } else {
      const t = Math.min(hMax, Math.max(limits.hold_min_tenths, g.tenths + delta));
      onChange({ ...rule, gesture: { kind: "hold", tenths: t } });
    }
  };
  const setKind = (kind: "click" | "hold") => {
    if (kind === g.kind) return;
    onChange({ ...rule, gesture: kind === "click" ? { kind, count: 1 } : { kind, tenths: 12 } });
  };
  const addable = EFFECTS.filter((e) => canAdd(rule.effects, e));
  const effects = sortEffects(rule.effects);
  const label = (e: GestureEffect) => (e === "start" && rule.effects.includes("clip") ? s.effectWithClip.start : s.effect[e]);
  const atMin = g.kind === "click" ? g.count <= 1 : g.tenths <= limits.hold_min_tenths;
  const atMax = g.kind === "click" ? g.count >= limits.max_clicks : g.tenths >= hMax;

  return (
    <li className={`rule${problem ? " rule--bad" : ""}`} aria-label={`Rule ${index + 1}`}>
      <div className="rule__blocks">
        <span className="block block--when">
          <span className="block__label">{b.when}</span>
          <span className="seg" role="group" aria-label={b.when}>
            {(["click", "hold"] as const).map((k) => (
              <button
                key={k}
                type="button"
                className={`seg__btn${g.kind === k ? " seg__btn--on" : ""}`}
                aria-pressed={g.kind === k}
                onClick={() => setKind(k)}
              >
                {b[k]}
              </button>
            ))}
          </span>
          <span className="stepper">
            <button type="button" className="stepper__btn" aria-label={g.kind === "click" ? b.fewer : b.shorter} disabled={atMin} onClick={() => step(-1)}>
              −
            </button>
            <span className="stepper__value">{g.kind === "click" ? b.times(g.count) : b.seconds(formatSeconds(g.tenths))}</span>
            <button type="button" className="stepper__btn" aria-label={g.kind === "click" ? b.more : b.longer} disabled={atMax} onClick={() => step(1)}>
              +
            </button>
          </span>
        </span>

        <span className="block block--only">
          <span className="block__label">{b.only}</span>
          <select
            className="block__select"
            aria-label={b.only}
            value={rule.when}
            onChange={(e) => onChange({ ...rule, when: e.target.value as GestureWhen })}
          >
            {(["always", "idle", "recording"] as const).map((w) => (
              <option key={w} value={w}>
                {s.when[w]}
              </option>
            ))}
          </select>
        </span>

        <span className="block block--do">
          <span className="block__label">{b.do}</span>
          {effects.map((e, k) => (
            <span key={e} className="effect">
              {k > 0 && <span className="effect__plus">+</span>}
              <span className="effect__name">{label(e)}</span>
              <button
                type="button"
                className="effect__x"
                aria-label={b.removeEffect(label(e))}
                onClick={() => onChange({ ...rule, effects: rule.effects.filter((x) => x !== e) })}
              >
                <CloseIcon className="icon" />
              </button>
            </span>
          ))}
          {addable.length > 0 && (
            <select
              className={`block__select block__select--add${rule.effects.length ? " block__select--more" : ""}`}
              aria-label={b.addEffectHint}
              title={b.addEffectHint}
              value=""
              onChange={(e) => {
                const v = e.target.value as GestureEffect;
                if (v) onChange({ ...rule, effects: sortEffects([...rule.effects, v]) });
              }}
            >
              <option value="">{rule.effects.length ? "+" : `+ ${b.addEffect}`}</option>
              {addable.map((e) => (
                <option key={e} value={e}>
                  {e === "start" && rule.effects.includes("clip") ? s.effectWithClip.start : s.effect[e]}
                </option>
              ))}
            </select>
          )}
        </span>
      </div>
      <button type="button" className="iconbtn iconbtn--quiet rule__remove" aria-label={b.removeRule} title={b.removeRule} onClick={onRemove}>
        <CloseIcon className="icon" />
      </button>
      <p className={`rule__say${problem ? " rule__say--bad" : ""}`}>{problem ?? describeRule(rule, prerollS)}</p>
    </li>
  );
}
