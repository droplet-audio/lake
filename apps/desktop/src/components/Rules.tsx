import { useCallback, useEffect, useState } from "react";
import type { LakeApi, PluginList, RuleListing, RuleView } from "../api/types";
import { strings } from "../strings";

interface Props {
  api: LakeApi;
  onReveal: (path: string) => void;
  onError: (e: unknown) => void;
}

function Row({ rule, busy, onToggle }: { rule: RuleView; busy: boolean; onToggle: (on: boolean) => void }) {
  const t = strings.rules;
  const ran = !rule.on ? t.off : rule.ran_week === 0 ? t.notThisWeek : t.ranThisWeek(rule.ran_week);
  const from = rule.file === "built in" ? t.builtIn : rule.file;
  return (
    <li className={`rule${rule.on ? "" : " rule--off"}`}>
      <div className="rule__main">
        <div className="rule__title">{rule.title || rule.id}</div>
        <div className="rule__says" title={t.whenEvents(rule.when.join(", "))}>
          <span className="rule__word">{t.when}</span>
          <code className="rule__cond">{rule.cond || t.always}</code>
          <span className="rule__word">{t.then}</span>
          {rule.then.map((a, i) => (
            <span key={i} className="rule__then">
              {a.title ?? t.core[a.action] ?? a.action}
            </span>
          ))}
        </div>
        <div className="rule__note">
          {ran} · {from}
        </div>
      </div>
      <input
        type="checkbox"
        className="switch"
        aria-label={t.switchLabel(rule.title || rule.id)}
        checked={rule.on}
        disabled={busy}
        onChange={(e) => onToggle(e.target.checked)}
      />
    </li>
  );
}

/** The rules Lake follows, each with a switch, and the plugins that give them things to do. */
export function Rules({ api, onReveal, onError }: Props) {
  const t = strings.rules;
  const [listing, setListing] = useState<RuleListing | null>(null);
  const [plugins, setPlugins] = useState<PluginList | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  useEffect(() => {
    api.listRules().then(setListing).catch(onError);
    api.listPlugins().then(setPlugins).catch(onError);
  }, [api, onError]);
  const toggle = useCallback(
    (rule: string, on: boolean) => {
      setBusy(rule);
      api
        .setRuleOn(rule, on)
        .then(setListing)
        .catch(onError)
        .finally(() => setBusy(null));
    },
    [api, onError],
  );
  return (
    <article className="rules" aria-label={t.title}>
      <p className="rules__intro">{t.intro}</p>
      <section className="panel" aria-label={t.yours}>
        <div className="rules__head">
          <h2 className="panel__title">{t.yours}</h2>
          {listing && (
            <button type="button" className="btn btn--small" title={listing.folder} onClick={() => onReveal(listing.folder)}>
              {t.showFolder}
            </button>
          )}
        </div>
        <ul className="rules__list">
          {listing?.rules.map((r) => (
            <Row key={r.id} rule={r} busy={busy === r.id} onToggle={(on) => toggle(r.id, on)} />
          ))}
        </ul>
        <p className="rules__hint">{t.filesHint}</p>
      </section>
      {listing && listing.problems.length > 0 && (
        <section className="panel" aria-label={t.problems}>
          <h2 className="panel__title">{t.problems}</h2>
          <ul className="rules__list">
            {listing.problems.map((p, i) => (
              <li key={i} className="rule">
                <div className="rule__main">
                  <div className="rule__title">{[p.file, p.rule].filter(Boolean).join(" · ")}</div>
                  <div className="rule__note rule__note--text">{p.error ? t.leftOut(p.message) : p.message}</div>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
      {plugins && (
        <section className="panel" aria-label={t.plugins}>
          <div className="rules__head">
            <h2 className="panel__title">{t.plugins}</h2>
            <span className="rules__buttons">
              <button type="button" className="btn btn--small" title={plugins.scripts_folder} onClick={() => onReveal(plugins.scripts_folder)}>
                {t.showScripts}
              </button>
              <button type="button" className="btn btn--small" title={plugins.folder} onClick={() => onReveal(plugins.folder)}>
                {t.showFolder}
              </button>
            </span>
          </div>
          <ul className="rules__list">
            {plugins.plugins.map((p) => (
              <li key={p.name} className={`rule${p.problem ? " rule--off" : ""}`}>
                <div className="rule__main">
                  <div className="rule__title">{p.actions.map((a) => a.title).join(", ") || p.name}</div>
                  <div className="rule__note">
                    {p.problem ? t.notLoaded(p.problem) : p.dir ? t.fromFolder(p.name) : t.builtIn}
                    {" · "}
                    <code>{p.actions.map((a) => a.id).join(", ")}</code>
                  </div>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
    </article>
  );
}
