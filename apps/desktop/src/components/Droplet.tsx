import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceClip, DeviceState, Gesture, GestureLight, LightColour, LightLength, SyncEvent, GestureMap, GestureRule, GestureWhen, LakeApi } from "../api/types";
import { errorMessage, formatDateTime, formatDuration, formatMB } from "../lib/format";
import {
  DEFAULT_LIMITS,
  DEFAULT_POWER_OFF,
  describeEffects,
  describeRule,
  type EffectParts,
  formatSeconds,
  gestureName,
  holdMax,
  joinEffects,
  LIGHT_COLOURS,
  LIGHT_LENGTHS,
  SWATCH,
  type Limits,
  powerOffProblem,
  type PrerollChoice,
  PRESETS,
  problems,
  type RecChoice,
  sameRules,
  sortEffects,
  sortRules,
  splitEffects,
} from "../lib/gestures";
import { strings } from "../strings";
import { CheckIcon, ImportIcon, PlusIcon, RefreshIcon, TrashIcon, UndoIcon } from "./Icons";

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
      setState({ connected: false, serial: null, hello: null, status: null, gestures: null, gestures_error: null, clips: [], error: errorMessage(e) });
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
              <RefreshIcon />
              {s.checkAgain}
            </button>
          </div>
        </section>
      )}

      {connected && state && <DevicePanel api={api} state={state} onChanged={() => void check()} />}
      {connected && state && <ClipsPanel api={api} clips={state.clips} onChanged={() => void check()} />}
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

function ClipsPanel({ api, clips, onChanged }: { api: LakeApi; clips: DeviceClip[]; onChanged: () => void }) {
  const c = s.clips;
  // stored in lake.toml [droplet]: the plug-in sync reads them too
  const [prefs, setPrefs] = useState({ auto_sync: true, delete_after_sync: true });
  const deleteAfter = prefs.delete_after_sync;
  useEffect(() => {
    void api.getConfig().then((cfg) => setPrefs(cfg.droplet));
  }, [api]);
  const savePref = async (change: Partial<typeof prefs>) => {
    setPrefs((p) => ({ ...p, ...change }));
    try {
      const cfg = await api.getConfig();
      const saved = await api.setConfig({ ...cfg, droplet: { ...cfg.droplet, ...change } });
      setPrefs(saved.droplet);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  const [progress, setProgress] = useState<SyncEvent | null>(null);
  const [error, setError] = useState<string | null>(null);
  const running = progress?.state === "running";
  const changed = useRef(onChanged);
  useEffect(() => {
    changed.current = onChanged;
  }, [onChanged]);

  useEffect(() => {
    const sub = api.onDeviceSync((e) => {
      setProgress(e);
      if (e.state === "done") changed.current();
    });
    return () => {
      void sub.then((unlisten) => unlisten());
    };
  }, [api]);

  const fresh = clips.filter((k) => !k.open && !k.synced);
  const start = async () => {
    setError(null);
    setProgress({ state: "running", index: 0, total: fresh.length, bytes: 0, clip_bytes: 1 });
    try {
      await api.deviceSync(deleteAfter);
    } catch (e) {
      setProgress(null);
      setError(errorMessage(e));
    }
  };

  const status = (k: DeviceClip) => (k.open ? c.recordingNow : k.synced ? c.synced : c.new);
  const done = progress?.state === "done" ? progress : null;

  return (
    <section className="panel" aria-label={c.title}>
      <div className="panel__title gmap__title">
        <h2>{c.title}</h2>
        <span className="gmap__count">{c.count(clips.length)}</span>
      </div>
      {clips.length === 0 ? (
        <p className="panel__hint droplet__pad">{c.empty}</p>
      ) : (
        <div className="gmap clips" role="table" aria-label={c.title}>
          <div className="gmap__row clips__row gmap__row--head" role="row">
            <span role="columnheader">{c.colRecorded}</span>
            <span role="columnheader">{c.colLength}</span>
            <span role="columnheader">{c.colSize}</span>
            <span role="columnheader">{c.colState}</span>
          </div>
          {clips.map((k) => (
            <div key={`${k.start}-${k.id}`} className="gmap__item" role="row">
              <div className="gmap__row clips__row">
                <span role="cell">
                  {k.start > 1e9 ? formatDateTime(new Date(k.start * 1000).toISOString()) : c.noClock}
                  {k.time_approx && <span className="field__hint"> {c.approx}</span>}
                </span>
                <span role="cell" className="gmap__when">
                  {formatDuration(k.duration_ms)}
                </span>
                <span role="cell" className="gmap__when">
                  {formatMB(k.bytes)}
                </span>
                <span role="cell" className={`clips__state${k.synced ? " clips__state--done" : ""}`}>
                  {status(k)}
                </span>
              </div>
            </div>
          ))}
        </div>
      )}
      <div className="panel__footer droplet__footer">
        <label className="gform__check">
          <input type="checkbox" checked={prefs.auto_sync} onChange={(e) => void savePref({ auto_sync: e.target.checked })} />
          {c.autoSync}
        </label>
        <label className="gform__check">
          <input type="checkbox" checked={deleteAfter} disabled={running} onChange={(e) => void savePref({ delete_after_sync: e.target.checked })} />
          {c.deleteAfter}
        </label>
        <span className="droplet__spacer" />
        {running && progress.state === "running" && (
          <span className="field__hint" role="status">
            {c.progress(progress.index, progress.total, Math.round((100 * progress.bytes) / Math.max(1, progress.clip_bytes)))}
          </span>
        )}
        {done && (
          <span className={done.errors.length ? "droplet__error" : "settings__saved"} role="status" title={done.errors.join("\n")}>
            {c.done(done.imported, done.deleted, done.errors.length)}
          </span>
        )}
        {error && (
          <span className="droplet__error" role="alert">
            {error}
          </span>
        )}
        <button type="button" className="btn btn--small btn--primary" disabled={running || fresh.length === 0} onClick={() => void start()}>
          <ImportIcon />
          {running ? c.syncing : c.sync(fresh.length)}
        </button>
      </div>
      {done && done.errors.length > 0 && (
        <ul className="clips__errors">
          {done.errors.map((e) => (
            <li key={e}>{e}</li>
          ))}
        </ul>
      )}
    </section>
  );
}

const PREROLL_CHOICES = [10, 15, 20, 30, 45, 60, 120, 180, 300, 600];

function DevicePanel({ api, state, onChanged }: { api: LakeApi; state: DeviceState; onChanged: () => void }) {
  const st = state.status;
  const d = s.device;
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!st || !state.hello) return null;

  const min = st.preroll_min_s ?? 5;
  const max = st.preroll_max_s;
  const current = st.preroll_s;
  const choices =
    max === null || current === null
      ? []
      : [...new Set([...PREROLL_CHOICES.filter((c) => c >= min && c <= max), max, current])].sort((a, b) => a - b);

  const setLength = async (seconds: number) => {
    setSaving(true);
    setError(null);
    try {
      await api.setPreroll(seconds);
      onChanged();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  };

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
      {choices.length > 0 && current !== null && max !== null && (
        <div className="field">
          <div className="field__label">
            <span>{d.prerollLength}</span>
            <span className="field__hint">{error ?? d.prerollLengthHint(max)}</span>
          </div>
          <div className="field__control">
            {saving && <span className="field__hint">{d.prerollSaving}</span>}
            <select
              className="select"
              aria-label={d.prerollLength}
              value={current}
              disabled={saving}
              onChange={(e) => void setLength(Number(e.target.value))}
            >
              {choices.map((c) => (
                <option key={c} value={c}>
                  {d.prerollOption(c)}
                </option>
              ))}
            </select>
          </div>
        </div>
      )}
      <div className="field">
        <span>{d.storage}</span>
        <span className="field__value">{d.storageValue(st.free_s, state.hello.clips)}</span>
      </div>
      {state.serial && (
        <div className="field">
          <div className="field__label">
            <span>{d.id}</span>
            <span className="field__hint">{d.idHint}</span>
          </div>
          <span className="field__value mono">{state.serial}</span>
        </div>
      )}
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

/** Which row has its editor open: a rule by index, the switch-off rule, or none. */
type Open = number | "off" | null;

function ButtonPanel({ api, map, unsupported, prerollS, onSaved }: ButtonPanelProps) {
  const b = s.button;
  const deviceRules = map?.rules ?? null;
  const deviceOff = map?.power_off_tenths ?? DEFAULT_POWER_OFF;
  const limits: Limits = map ?? DEFAULT_LIMITS;
  const [draft, setDraft] = useState<GestureRule[] | null>(deviceRules && sortRules(deviceRules));
  const [seen, setSeen] = useState<GestureRule[] | null>(deviceRules);
  const [off, setOff] = useState(deviceOff);
  const [seenOff, setSeenOff] = useState(deviceOff);
  const [open, setOpen] = useState<Open>(null);
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState(0);
  const [saveError, setSaveError] = useState<string | null>(null);

  // A changed map on the device replaces the draft only while nothing is edited.
  if (deviceRules && (!seen || !sameRules(deviceRules, seen) || deviceOff !== seenOff)) {
    if (!draft || !seen || (sameRules(draft, sortRules(seen)) && off === seenOff)) {
      setDraft(sortRules(deviceRules));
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
  const dirty = !sameRules(sortRules(draft), sortRules(map.rules)) || off !== map.power_off_tenths;
  const preset = PRESETS.find((p) => sameRules(sortRules(p.rules()), sortRules(draft)) && p.powerOff === off)?.id ?? "custom";
  const full = draft.length >= limits.max_rules;

  const edit = (next: GestureRule[], nextOff = off) => {
    setDraft(next);
    setOff(nextOff);
    setSaveError(null);
  };
  const update = (i: number, r: GestureRule) => edit(draft.map((x, j) => (j === i ? r : x)));
  // Rows keep their place while one is open (so controls don't jump under the
  // pointer) and fall into gesture order when it closes.
  const toggleOpen = (next: Open) => {
    setOpen(open === next ? null : next);
    setDraft(sortRules(draft));
  };

  const save = async () => {
    setSaving(true);
    setSaveError(null);
    try {
      const m = await api.setGestures(
        off,
        draft.map((r) => ({ ...r, effects: sortEffects(r.effects) })),
      );
      setDraft(sortRules(m.rules));
      setSeen(m.rules);
      setOff(m.power_off_tenths);
      setSeenOff(m.power_off_tenths);
      setOpen(null);
      onSaved(m);
      setSavedAt(Date.now());
    } catch (e) {
      setSaveError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  };

  const addRule = () => {
    const used = new Set(draft.map((r) => (r.gesture.kind === "click" ? r.gesture.count : 0)));
    let n = 1;
    while (used.has(n) && n < limits.max_clicks) n++;
    const sorted = sortRules(draft);
    edit([...sorted, { gesture: { kind: "click", count: n }, when: "always", effects: [] }]);
    setOpen(sorted.length);
  };

  return (
    <section className="panel" aria-label={b.title}>
      <div className="panel__title gmap__title">
        <h2>{b.title}</h2>
        <span className={`gmap__count${full ? " gmap__count--full" : ""}`} title={b.full(limits.max_rules)}>
          {b.count(draft.length, limits.max_rules)}
        </span>
      </div>
      <p className="panel__hint">{b.hint}</p>

      <div className="gmap" role="table" aria-label={b.title}>
        <div className="gmap__row gmap__row--head" role="row">
          <span role="columnheader">{b.colGesture}</span>
          <span role="columnheader">{b.colWhen}</span>
          <span role="columnheader">{b.colDoes}</span>
          <span aria-hidden />
        </div>
        {draft.length === 0 && <p className="gmap__empty">{b.empty}</p>}
        {draft.map((r, i) => (
          <RuleRow
            key={i}
            rule={r}
            open={open === i}
            limits={limits}
            holdMax={holdMax(off, limits)}
            problem={issues[i]}
            prerollS={prerollS}
            onToggle={() => toggleOpen(i)}
            onChange={(next) => update(i, next)}
            onRemove={() => {
              edit(sortRules(draft.filter((_, j) => j !== i)));
              setOpen(null);
            }}
          />
        ))}
        <OffRow
          off={off}
          limits={limits}
          problem={offIssue}
          open={open === "off"}
          onToggle={() => toggleOpen("off")}
          onChange={(next) => edit(draft, next)}
        />
      </div>

      <div className="panel__footer droplet__footer">
        <button type="button" className="btn btn--small" disabled={full} title={full ? b.full(limits.max_rules) : undefined} onClick={addRule}>
          <PlusIcon />
          {b.addRule}
        </button>
        <label className="droplet__preset">
          <span className="field__hint">{b.preset}</span>
          <select
            className="select"
            value={preset}
            onChange={(e) => {
              const p = PRESETS.find((x) => x.id === e.target.value);
              if (p) {
                edit(sortRules(p.rules()), p.powerOff);
                setOpen(null);
              }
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
        <button
          type="button"
          className="btn btn--small btn--quiet"
          disabled={!dirty || saving}
          onClick={() => {
            edit(sortRules(map.rules), map.power_off_tenths);
            setOpen(null);
          }}
        >
          <UndoIcon />
          {b.reset}
        </button>
        <button type="button" className="btn btn--small btn--primary" disabled={!dirty || !valid || saving} onClick={() => void save()}>
          <CheckIcon />
          {saving ? b.saving : b.save}
        </button>
      </div>
    </section>
  );
}

/** A labelled row of exclusive choices. */
function Choice<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string; disabled?: boolean }[];
  onChange: (v: T) => void;
}) {
  return (
    <span className="segctl" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={value === o.value}
          disabled={o.disabled}
          className={`segctl__btn${value === o.value ? " segctl__btn--on" : ""}`}
          onClick={() => onChange(o.value)}
        >
          {o.label}
        </button>
      ))}
    </span>
  );
}

function Stepper({
  value,
  fewer,
  more,
  atMin,
  atMax,
  onStep,
}: {
  value: string;
  fewer: string;
  more: string;
  atMin: boolean;
  atMax: boolean;
  onStep: (delta: number) => void;
}) {
  return (
    <span className="stepper">
      <button type="button" className="stepper__btn" aria-label={fewer} disabled={atMin} onClick={() => onStep(-1)}>
        −
      </button>
      <span className="stepper__value">{value}</span>
      <button type="button" className="stepper__btn" aria-label={more} disabled={atMax} onClick={() => onStep(1)}>
        +
      </button>
    </span>
  );
}

function LightChip({ light }: { light: GestureLight }) {
  return (
    <span className="lightchip" title={s.lightPhrase(light)}>
      <span className={`swatch swatch--${light.length}`} style={{ background: SWATCH[light.colour] }} aria-hidden />
      {light.blinks > 1 && <span className="lightchip__n">{s.button.blinks(light.blinks)}</span>}
    </span>
  );
}

/** Colour swatches (or none), then blinks and length once a colour is picked. */
function LightPicker({ light, onChange }: { light: GestureLight | null; onChange: (l: GestureLight | null) => void }) {
  const b = s.button;
  const pick = (colour: LightColour | null) =>
    onChange(colour ? { colour, blinks: light?.blinks ?? 1, length: light?.length ?? "medium" } : null);
  return (
    <span className="gform__control gform__control--wrap">
      <span className="swatches" role="radiogroup" aria-label={b.light}>
        <button
          type="button"
          role="radio"
          aria-checked={!light}
          className={`swatchbtn swatchbtn--none${!light ? " swatchbtn--on" : ""}`}
          title={b.lightNone}
          onClick={() => pick(null)}
        >
          <span className="swatch swatch--none" aria-hidden />
        </button>
        {LIGHT_COLOURS.map((c) => (
          <button
            key={c}
            type="button"
            role="radio"
            aria-checked={light?.colour === c}
            aria-label={s.colourName[c]}
            title={s.colourName[c]}
            className={`swatchbtn${light?.colour === c ? " swatchbtn--on" : ""}`}
            onClick={() => pick(c)}
          >
            <span className="swatch" style={{ background: SWATCH[c] }} aria-hidden />
          </button>
        ))}
      </span>
      {light && (
        <>
          <Stepper
            value={b.blinks(light.blinks)}
            fewer={b.fewer}
            more={b.more}
            atMin={light.blinks <= 1}
            atMax={light.blinks >= 4}
            onStep={(d) => onChange({ ...light, blinks: Math.min(4, Math.max(1, light.blinks + d)) })}
          />
          <Choice<LightLength>
            label={b.light}
            value={light.length}
            options={LIGHT_LENGTHS.map((l) => ({ value: l, label: b.lightLength[l] }))}
            onChange={(length) => onChange({ ...light, length })}
          />
        </>
      )}
    </span>
  );
}

function Chevron({ open }: { open: boolean }) {
  return (
    <svg className={`gmap__chev${open ? " gmap__chev--open" : ""}`} viewBox="0 0 16 16" aria-hidden>
      <path d="M6 4l4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

interface RuleRowProps {
  rule: GestureRule;
  open: boolean;
  limits: Limits;
  holdMax: number;
  problem: string | null;
  prerollS: number | null;
  onToggle: () => void;
  onChange: (r: GestureRule) => void;
  onRemove: () => void;
}

function RuleRow({ rule, open, limits, holdMax: hMax, problem, prerollS, onToggle, onChange, onRemove }: RuleRowProps) {
  const b = s.button;
  const g = rule.gesture;
  const parts = splitEffects(rule.effects);
  const setParts = (p: Partial<EffectParts>) => onChange({ ...rule, effects: joinEffects({ ...parts, ...p }) });
  const step = (delta: number) => {
    const next: Gesture =
      g.kind === "click"
        ? { kind: "click", count: Math.min(limits.max_clicks, Math.max(1, g.count + delta)) }
        : { kind: "hold", tenths: Math.min(hMax, Math.max(limits.hold_min_tenths, g.tenths + delta)) };
    onChange({ ...rule, gesture: next });
  };
  const setKind = (kind: "click" | "hold") => {
    if (kind !== g.kind) onChange({ ...rule, gesture: kind === "click" ? { kind, count: 1 } : { kind, tenths: 12 } });
  };
  // a clip either stands alone or starts a recording that keeps going
  const clipBlocked = parts.rec === "stop" || parts.rec === "toggle";

  return (
    <div className={`gmap__item${open ? " gmap__item--open" : ""}${problem ? " gmap__item--bad" : ""}`} role="rowgroup">
      <button type="button" className="gmap__row" role="row" aria-expanded={open} onClick={onToggle}>
        <span className="gmap__gesture" role="cell">
          {gestureName(g)}
        </span>
        <span className="gmap__when" role="cell">
          {s.when[rule.when]}
        </span>
        <span className={`gmap__does${rule.effects.length || rule.light ? "" : " gmap__does--empty"}`} role="cell">
          {describeEffects(rule.effects, prerollS) || (rule.light ? b.lightOnly : b.nothingYet)}
          {rule.light && <LightChip light={rule.light} />}
        </span>
        <span className="gmap__edit" role="cell">
          {problem && <span className="gmap__flag" aria-label={problem} />}
          <Chevron open={open} />
        </span>
      </button>
      {!open && problem && <p className="gmap__problem">{problem}</p>}
      {open && (
        <div className="gmap__editor">
          <div className="gform">
            <span className="gform__label">{b.gesture}</span>
            <span className="gform__control">
              <Choice
                label={b.gesture}
                value={g.kind}
                options={[
                  { value: "click", label: b.click },
                  { value: "hold", label: b.hold },
                ]}
                onChange={setKind}
              />
              <Stepper
                value={g.kind === "click" ? b.times(g.count) : b.seconds(formatSeconds(g.tenths))}
                fewer={g.kind === "click" ? b.fewer : b.shorter}
                more={g.kind === "click" ? b.more : b.longer}
                atMin={g.kind === "click" ? g.count <= 1 : g.tenths <= limits.hold_min_tenths}
                atMax={g.kind === "click" ? g.count >= limits.max_clicks : g.tenths >= hMax}
                onStep={step}
              />
            </span>

            <span className="gform__label">{b.when}</span>
            <Choice<GestureWhen>
              label={b.when}
              value={rule.when}
              options={(["always", "idle", "recording"] as const).map((w) => ({ value: w, label: s.when[w] }))}
              onChange={(w) => onChange({ ...rule, when: w })}
            />

            <span className="gform__sep" aria-hidden />

            <span className="gform__label">{b.clip}</span>
            <label className={`gform__check${clipBlocked ? " gform__check--off" : ""}`} title={clipBlocked ? b.clipNeedsStart : undefined}>
              <input
                type="checkbox"
                checked={parts.clip}
                disabled={clipBlocked}
                onChange={(e) => setParts({ clip: e.target.checked })}
              />
              {b.clipLabel(prerollS)}
            </label>

            <span className="gform__label">{b.recording}</span>
            <Choice<RecChoice>
              label={b.recording}
              value={parts.rec}
              options={[
                { value: "none", label: b.nothing },
                { value: "start", label: parts.clip ? b.keepRecording : b.recChoice.start },
                { value: "stop", label: b.recChoice.stop, disabled: parts.clip },
                { value: "toggle", label: b.recChoice.toggle, disabled: parts.clip },
              ]}
              onChange={(rec) => setParts({ rec })}
            />

            <span className="gform__label">{b.preroll}</span>
            <Choice<PrerollChoice>
              label={b.preroll}
              value={parts.preroll}
              options={[
                { value: "none", label: b.nothing },
                { value: "preroll_on", label: b.prerollChoice.preroll_on },
                { value: "preroll_off", label: b.prerollChoice.preroll_off },
                { value: "preroll_toggle", label: b.prerollChoice.preroll_toggle },
              ]}
              onChange={(preroll) => setParts({ preroll })}
            />

            <span className="gform__label">{b.light}</span>
            <LightPicker light={rule.light ?? null} onChange={(light) => onChange({ ...rule, light })} />
          </div>
          <div className="gmap__editor-foot">
            <p className={`gmap__say${problem ? " gmap__say--bad" : ""}`}>{problem ?? describeRule(rule, prerollS)}</p>
            <button type="button" className="btn btn--small btn--quiet btn--danger" onClick={onRemove}>
              <TrashIcon />
              {b.removeRule}
            </button>
            <button type="button" className="btn btn--small" onClick={onToggle}>
              {b.done}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function OffRow({
  off,
  limits,
  problem,
  open,
  onToggle,
  onChange,
}: {
  off: number;
  limits: Limits;
  problem: string | null;
  open: boolean;
  onToggle: () => void;
  onChange: (tenths: number) => void;
}) {
  const b = s.button;
  return (
    <div className={`gmap__item gmap__item--fixed${open ? " gmap__item--open" : ""}${problem ? " gmap__item--bad" : ""}`} role="rowgroup">
      <button type="button" className="gmap__row" role="row" aria-expanded={open} onClick={onToggle}>
        <span className="gmap__gesture" role="cell">
          {s.holdName(formatSeconds(off))}
        </span>
        <span className="gmap__when" role="cell">
          {s.when.always}
        </span>
        <span className="gmap__does" role="cell">
          {b.offEffect}
          <span className="gmap__tag">{b.offLock}</span>
        </span>
        <span className="gmap__edit" role="cell">
          <Chevron open={open} />
        </span>
      </button>
      {open && (
        <div className="gmap__editor">
          <div className="gform">
            <span className="gform__label">{b.hold}</span>
            <Stepper
              value={b.seconds(formatSeconds(off))}
              fewer={b.shorter}
              more={b.longer}
              atMin={off <= limits.power_off_min_tenths}
              atMax={off >= limits.power_off_max_tenths}
              onStep={(d) => onChange(Math.min(limits.power_off_max_tenths, Math.max(limits.power_off_min_tenths, off + 5 * d)))}
            />
          </div>
          <div className="gmap__editor-foot">
            <p className={`gmap__say${problem ? " gmap__say--bad" : ""}`}>
              {problem ?? b.offSay(formatSeconds(off), formatSeconds(off - limits.countdown_tenths))}
            </p>
            <button type="button" className="btn btn--small" onClick={onToggle}>
              {b.done}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
