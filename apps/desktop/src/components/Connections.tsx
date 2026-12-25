import { useCallback, useEffect, useRef, useState } from "react";
import type { ConnectionChoice, ConnectionStatus, LakeApi } from "../api/types";
import { keyStepDone } from "../lib/connections";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { CheckIcon, ExternalIcon, GearIcon, TrashIcon } from "./Icons";

type Api = Pick<LakeApi, "listConnections" | "testConnection" | "connectionChoices" | "connect" | "disconnect" | "openKeyPage">;

/** What a connection is allowed to do, in its own fixed words. */
function Declared({ c }: { c: ConnectionStatus }) {
  const t = strings.connections;
  const rows: [string, string, boolean][] = [
    [t.goesTo, c.hosts.join(", "), true],
    [t.sends, c.sends, false],
    [t.never, c.never, false],
    [t.costs, c.costs, false],
    [t.keeps, c.keeps, false],
  ];
  return (
    <table className="declared">
      <tbody>
        {rows.map(([name, value, mono]) => (
          <tr key={name}>
            <th scope="row">{name}</th>
            <td className={mono ? "mono" : undefined}>{value}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/**
 * Setting one connection up, a screen at a time: what it may do, the key
 * (tried before it is kept, with what the service lets the person choose),
 * and the daily limits. Nothing is kept until the last button.
 */
function Setup({ c, api, onClose }: { c: ConnectionStatus; api: Api; onClose: (changed: boolean) => void }) {
  const t = strings.connections;
  const dialog = useRef<HTMLDialogElement>(null);
  const [step, setStep] = useState(0);
  const [key, setKey] = useState("");
  const [checked, setChecked] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [choices, setChoices] = useState<Record<string, ConnectionChoice[]>>({});
  const [settings, setSettings] = useState<Record<string, string>>(c.settings);
  const [caps, setCaps] = useState<Record<string, number>>(() => Object.fromEntries(c.used.map((u) => [u.name, u.cap])));
  const kept = c.has_key === true;
  const keyStep = c.setup.find((s) => s.kind === "key");
  const chooseSteps = c.setup.filter((s) => s.kind === "choose");

  useEffect(() => {
    const d = dialog.current;
    if (d && !d.open) d.showModal();
  }, []);

  const check = () => {
    setBusy(true);
    setError(null);
    const pasted = key.trim() || null;
    api
      .testConnection(c.id, pasted)
      .then(async (note) => {
        const lists: Record<string, ConnectionChoice[]> = {};
        for (const s of chooseSteps) lists[s.id] = await api.connectionChoices(c.id, s.id, pasted);
        setChoices(lists);
        setChecked(note);
      })
      .catch((e) => {
        setChecked(null);
        setError(errorMessage(e));
      })
      .finally(() => setBusy(false));
  };
  const finish = () => {
    setBusy(true);
    setError(null);
    api
      .connect(c.id, key.trim() || null, settings, caps)
      .then(() => onClose(true))
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setBusy(false));
  };

  const screens = 3;
  return (
    <dialog ref={dialog} className="setup" aria-labelledby="setup-title" onClose={() => onClose(false)}>
      <div className="setup__eyebrow">{t.eyebrow(step + 1, screens)}</div>
      <h2 id="setup-title" className="setup__title">
        {step === 0 ? t.connectTitle(c.name) : step === 1 ? (kept ? t.keyKeptTitle : (keyStep?.label ?? t.keyTitle)) : t.limitsTitle}
      </h2>
      <p className="setup__body">{step === 0 ? c.about : step === 1 ? (kept ? t.keyKept : keyStep?.help || t.keyBody(c.name)) : t.limitsBody}</p>
      <div className="setup__bar" aria-hidden="true">
        {Array.from({ length: screens }, (_, n) => (
          <span key={n} className={n <= step ? "setup__seg setup__seg--done" : "setup__seg"} />
        ))}
      </div>

      {step === 0 && (
        <>
          <Declared c={c} />
          <p className="setup__body">{t.promise}</p>
        </>
      )}

      {step === 1 && (
        <>
          <button type="button" className="btn btn--small" onClick={() => void api.openKeyPage(c.id).catch((e) => setError(errorMessage(e)))}>
            <ExternalIcon />
            {t.openKeyPage(c.name)}
          </button>
          <label className="setup__field">
            <span className="setup__label">{t.keyLabel}</span>
            <input
              className="input mono"
              type="password"
              autoComplete="off"
              spellCheck={false}
              value={key}
              placeholder={kept ? t.keySaved : undefined}
              onChange={(e) => {
                setKey(e.target.value);
                setChecked(null);
              }}
            />
          </label>
          <button type="button" className="btn btn--small" disabled={busy || (!key.trim() && !kept)} onClick={check}>
            <CheckIcon />
            {busy ? t.checking : kept && !key.trim() ? t.checkSaved : t.check}
          </button>
          {checked !== null && (
            <div role="status">
              <div className="setup__works">✓ {t.works}</div>
              <p className="setup__body">{checked}</p>
            </div>
          )}
          {checked !== null &&
            chooseSteps.map((s) => (
              <label key={s.id} className="setup__field">
                <span className="setup__label">{s.label}</span>
                <select className="input" value={settings[s.id] ?? s.default} onChange={(e) => setSettings({ ...settings, [s.id]: e.target.value })}>
                  {(choices[s.id] ?? []).map((o) => (
                    <option key={o.value} value={o.value}>
                      {o.label}
                    </option>
                  ))}
                </select>
                {s.help && <span className="setup__hint">{s.help}</span>}
              </label>
            ))}
        </>
      )}

      {step === 2 && c.caps.some((cap) => cap.name === "search") && <p className="setup__body">{t.limitsNotSwitch(c.name)}</p>}
      {step === 2 &&
        c.caps.map((cap) => (
          <label key={cap.name} className="setup__field">
            <span className="setup__label">{t.perDay(cap.label)}</span>
            <input
              className="input setup__number"
              type="number"
              min={0}
              value={caps[cap.name] ?? cap.default}
              onChange={(e) => setCaps({ ...caps, [cap.name]: Math.max(0, Math.round(Number(e.target.value) || 0)) })}
            />
          </label>
        ))}

      {error && (
        <p className="setup__error" role="alert">
          {error}
        </p>
      )}
      <div className="setup__actions">
        <button type="button" className="btn" onClick={() => (step === 0 ? onClose(false) : setStep(step - 1))}>
          {step === 0 ? t.cancel : t.back}
        </button>
        {step < screens - 1 ? (
          <button type="button" className="btn btn--primary" disabled={step === 1 && !keyStepDone({ kept, pasted: key, checked: checked !== null })} onClick={() => setStep(step + 1)}>
            {t.next}
          </button>
        ) : (
          <button type="button" className="btn btn--primary" disabled={busy} onClick={finish}>
            {t.finish}
          </button>
        )}
      </div>
    </dialog>
  );
}

/** Settings: every connection Lake has, how it is set up, and the way to set one up, turn it off or delete its key. */
export function Connections({ api }: { api: Api }) {
  const t = strings.connections;
  const [all, setAll] = useState<ConnectionStatus[]>([]);
  const [setting, setSetting] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    api
      .listConnections()
      .then(setAll)
      .catch((e) => setError(errorMessage(e)));
  }, [api]);
  useEffect(load, [load]);

  // a build with no connections has nothing to show
  if (all.length === 0) return null;
  const open = all.find((c) => c.id === setting);
  const act = (work: Promise<void>) => void work.then(load).catch((e) => setError(errorMessage(e)));
  return (
    <section className="panel" id="connections" aria-label={t.title}>
      <h2 className="panel__title">{t.title}</h2>
      <p className="panel__hint">{t.hint}</p>
      <ul className="connections">
        {all.map((c) => (
          <li key={c.id} className="connections__row">
            <div className="connections__what">
              <span className="connections__name">{c.name}</span>
              <span className="muted">
                {!c.on ? t.notSetUp : c.has_key === false ? t.keyGone : c.has_key === null ? t.noKeychain : t.on}
                {c.on && c.used.map((u) => ` · ${t.usedToday(u.today, u.cap, u.label)}`).join("")}
              </span>
              <span className="muted">
                {t.goesTo} <span className="mono">{c.hosts.join(", ")}</span>
              </span>
            </div>
            <button type="button" className="btn btn--small" onClick={() => setSetting(c.id)}>
              <GearIcon />
              {c.on ? t.change : t.setUp}
            </button>
            {c.on && (
              <button type="button" className="btn btn--quiet btn--small" onClick={() => act(api.disconnect(c.id, false))}>
                {t.turnOff}
              </button>
            )}
            {(c.on || c.has_key) && (
              <button type="button" className="btn btn--quiet btn--small" title={t.forgetHint} onClick={() => act(api.disconnect(c.id, true))}>
                <TrashIcon />
                {t.forget}
              </button>
            )}
          </li>
        ))}
      </ul>
      {error && (
        <p className="setup__error" role="alert">
          {error}
        </p>
      )}
      {open && (
        <Setup
          key={open.id}
          c={open}
          api={api}
          onClose={(changed) => {
            setSetting(null);
            if (changed) load();
          }}
        />
      )}
    </section>
  );
}
