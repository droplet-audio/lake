import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { Config, ExportTemplate, KnownVoice, LabelInfo, LibraryLock, LoginItem, ModelProgressEvent, ModelStatus, UpdateChannel, UpdateInfo } from "../api/types";
import { errorMessage, formatMB, formatPercent } from "../lib/format";
import { modelStage } from "../lib/modelProgress";
import { currentPlatform } from "../lib/platform";
import { PAGE_PANELS, SETTINGS_PAGES, matchingPanels, searchWords, textMatches, type SettingsPage, type SettingsPanel } from "../lib/settingsNav";
import { applyTheme, loadTheme, type Theme } from "../lib/theme";
import { strings } from "../strings";
import { ChipIcon, CloseIcon, ExportIcon, FolderIcon, GearIcon, ImportIcon, LinkIcon, PersonIcon, PlusIcon, RefreshIcon, SearchIcon, TagIcon, TrashIcon } from "./Icons";
import { LibraryKeys } from "./LibraryKeys";
import { UpdatesPanel } from "./UpdatesPanel";

const PAGE_ICONS: Record<SettingsPage, ReactNode> = {
  general: <GearIcon />,
  library: <FolderIcon />,
  labels: <TagIcon />,
  speakers: <PersonIcon />,
  models: <ChipIcon />,
  export: <ExportIcon />,
  connections: <LinkIcon />,
};

/** One panel's place on the page: there when its page is open, or while a search looks through them all. */
function Slot({ id, show, children }: { id: SettingsPanel; show: (id: SettingsPanel) => boolean; children: ReactNode }) {
  if (!show(id)) return null;
  return (
    <div className="settings-pages__slot" data-panel={id}>
      {children}
    </div>
  );
}

interface Props {
  /** The page that is open, kept by the host so it is still open after a visit elsewhere. */
  page: SettingsPage;
  onPage: (page: SettingsPage) => void;
  config: Config;
  labels: LabelInfo[];
  libraryPath: string;
  version: string;
  models: ModelStatus[];
  modelProgress: ModelProgressEvent | null;
  revealLabel: string;
  onSave: (config: Config) => Promise<void>;
  onReveal: (path: string) => void;
  onPickFolder: () => Promise<string | null>;
  onExportAll: () => Promise<number>;
  onPullModel: (id: string) => Promise<void>;
  onReindex: () => Promise<number>;
  /** How many past searches Lake keeps; `null` until it has answered. */
  searchesKept: number | null;
  onClearSearches: () => Promise<void>;
  /** How many deleted memories are in the trash; `null` until Lake has answered. */
  trashCount: number | null;
  onEmptyTrash: () => Promise<void>;
  update: UpdateInfo | null;
  updateBusyReason: string | null;
  onUpdateCheck: () => Promise<void>;
  onUpdateDownload: () => Promise<void>;
  onUpdatePrefs: (prefs: { auto?: boolean; channel?: UpdateChannel }) => Promise<void>;
  onUpdateRestart: () => void;
  /** Whether the library is a protected one, and whether this build can make it one. */
  protection: Pick<LibraryLock, "protected" | "can_protect" | "touch_id" | "touch_id_why">;
  /** Lets a fingerprint open the library, or no longer; rejects with a sentence when the fingerprint is not given. */
  onTouchId: (on: boolean) => Promise<void>;
  /** Lake starts again to set protection up; rejects with a sentence when it cannot right now. */
  onProtect: () => Promise<void>;
  /** Lake starts again to turn protection off; rejects with a sentence when it cannot right now. */
  onUnprotect: () => Promise<void>;
  /** A protected library's passphrase and recovery words (`LakeApi.changePassphrase`, `LakeApi.recoveryWords`). */
  onChangePassphrase: (current: string | null, passphrase: string) => Promise<void>;
  onRecoveryWords: (secret: string | null) => Promise<string[]>;
  /** `null` until the system has answered. */
  loginItem: LoginItem | null;
  onLoginItem: (enabled: boolean) => Promise<void>;
  voices: KnownVoice[];
  onForgetVoice: (voice: string) => Promise<void>;
  onAddLabel: (name: string) => Promise<void>;
  onRemoveLabel: (id: string) => Promise<void>;
  /** The Connections panel, when this build has connections. */
  connections?: ReactNode;
}

export function Settings({
  page: askedPage,
  onPage,
  config,
  labels,
  libraryPath,
  version,
  models,
  modelProgress,
  revealLabel,
  onSave,
  onReveal,
  onPickFolder,
  onExportAll,
  onPullModel,
  onReindex,
  searchesKept,
  onClearSearches,
  trashCount,
  onEmptyTrash,
  update,
  updateBusyReason,
  onUpdateCheck,
  onUpdateDownload,
  onUpdatePrefs,
  onUpdateRestart,
  protection,
  onProtect,
  onUnprotect,
  onChangePassphrase,
  onRecoveryWords,
  onTouchId,
  loginItem,
  onLoginItem,
  voices,
  onForgetVoice,
  onAddLabel,
  onRemoveLabel,
  connections,
}: Props) {
  const [newLabel, setNewLabel] = useState("");
  const [labelError, setLabelError] = useState<string | null>(null);
  const [forgetting, setForgetting] = useState<string | null>(null);
  const [emptying, setEmptying] = useState(false);
  const [protecting, setProtecting] = useState(false);
  const [protectError, setProtectError] = useState<string | null>(null);
  const [touchIdError, setTouchIdError] = useState<string | null>(null);
  const [draft, setDraft] = useState<Config>(config);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [exportResult, setExportResult] = useState<string | null>(null);
  const [reindexResult, setReindexResult] = useState<string | null>(null);
  const [seenConfig, setSeenConfig] = useState(config);
  const [theme, setTheme] = useState<Theme>(() => loadTheme());
  const savedTimer = useRef(0);
  const [query, setQuery] = useState("");
  const body = useRef<HTMLDivElement>(null);
  const none = useRef<HTMLParagraphElement>(null);
  const searchBox = useRef<HTMLInputElement>(null);

  // A new config from the host (after a save, or an external change) replaces the draft.
  if (config !== seenConfig) {
    setSeenConfig(config);
    setDraft(config);
  }

  useEffect(() => () => window.clearTimeout(savedTimer.current), []);

  const save = async (next: Config) => {
    if (JSON.stringify(next) === JSON.stringify(config)) return;
    await onSave(next);
    setSaved(true);
    window.clearTimeout(savedTimer.current);
    savedTimer.current = window.setTimeout(() => setSaved(false), 1500);
  };

  /** Immediate save for toggles and selects. */
  const commit = (next: Config) => {
    setDraft(next);
    void save(next);
  };

  /** Deferred save for text inputs, on blur or Enter. */
  const flush = () => void save(draft);

  const run = async (key: string, fn: () => Promise<void>) => {
    setBusy(key);
    try {
      await fn();
    } finally {
      setBusy(null);
    }
  };

  const blurOnEnter = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") e.currentTarget.blur();
  };

  const downloadingId = modelProgress && !modelProgress.finished && !modelProgress.error ? modelProgress.id : null;
  const s = strings.settings;
  const platform = currentPlatform();

  const pages = SETTINGS_PAGES.filter((p) => p !== "connections" || connections);
  const page = pages.includes(askedPage) ? askedPage : "general";
  const pageNames: Record<SettingsPage, string> = {
    general: s.general.title,
    library: s.library.title,
    labels: s.labels.title,
    speakers: s.speakers.title,
    models: s.models.title,
    export: s.export.title,
    connections: strings.connections.title,
  };
  const searching = searchWords(query).length > 0;
  const show = (id: SettingsPanel) => searching || (PAGE_PANELS[page] as readonly string[]).includes(id);

  // A search reads what the panels say on screen, so it also finds a model, a label or a voice
  // by name. It runs after every draw, since what a panel says can change under the same search,
  // and it hides and marks by hand: nothing here is drawn again because of it.
  useLayoutEffect(() => {
    const root = body.current;
    if (!root) return;
    const slots = [...root.querySelectorAll<HTMLElement>("[data-panel]")];
    const texts: Partial<Record<SettingsPanel, string>> = {};
    for (const slot of slots) {
      const text = slot.textContent ?? "";
      if (text) texts[slot.dataset.panel as SettingsPanel] = text;
    }
    const found = searching ? matchingPanels(query, texts) : [];
    for (const slot of slots) slot.hidden = searching && !found.includes(slot.dataset.panel as SettingsPanel);
    if (none.current) none.current.hidden = found.length > 0;
    // the rows that say it are marked, so the eye lands on them in a long panel
    for (const row of root.querySelectorAll<HTMLElement>(".field")) {
      row.toggleAttribute("data-hit", searching && textMatches(row.textContent ?? "", query));
    }
  });

  const open = (p: SettingsPage) => {
    setQuery("");
    onPage(p);
  };

  return (
    <div className="settings-pages">
      <div className="settings-pages__side">
        <div className="search">
          <SearchIcon />
          <input
            ref={searchBox}
            className="input search__input"
            type="search"
            value={query}
            placeholder={s.nav.search}
            aria-label={s.nav.search}
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                e.preventDefault();
                e.stopPropagation();
                setQuery("");
              }
            }}
          />
          {query && (
            <button
              type="button"
              className="search__clear"
              aria-label={strings.topbar.clearSearch}
              onClick={() => {
                setQuery("");
                searchBox.current?.focus();
              }}
            >
              <CloseIcon />
            </button>
          )}
        </div>
        <nav className="settings-pages__nav" aria-label={s.nav.label}>
          {pages.map((p) => (
            <button
              key={p}
              type="button"
              className={!searching && p === page ? "settings-pages__item settings-pages__item--on" : "settings-pages__item"}
              aria-current={!searching && p === page ? "page" : undefined}
              onClick={() => open(p)}
            >
              {PAGE_ICONS[p]}
              <span>{pageNames[p]}</span>
            </button>
          ))}
        </nav>
        <span className="settings__saved" role="status">
          {saved ? s.saved : ""}
        </span>
      </div>

      <div className="settings-pages__body" ref={body}>
        {searching && (
          <p className="settings-pages__none" ref={none} role="status">
            {s.nav.none(query.trim())}
          </p>
        )}

        <Slot id="general" show={show}>
          {loginItem?.supported && (
            <section className="panel" aria-label={s.general.title}>
              <h2 className="panel__title">{s.general.title}</h2>
              <label className="field">
                <span className="field__label">{s.general.openAtLogin[platform]}</span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={loginItem.enabled}
                  disabled={busy === "login"}
                  onChange={(e) => {
                    const on = e.target.checked;
                    void run("login", () => onLoginItem(on));
                  }}
                />
              </label>
            </section>
          )}
        </Slot>

        <Slot id="appearance" show={show}>
          <section className="panel" aria-label={s.appearance.title}>
            <h2 className="panel__title">{s.appearance.title}</h2>
            <div className="field">
              <div className="field__label">
                <span>{s.appearance.theme}</span>
              </div>
              <div className="field__control">
                <select
                  className="select"
                  aria-label={s.appearance.theme}
                  value={theme}
                  onChange={(e) => {
                    const t = e.target.value as Theme;
                    setTheme(t);
                    applyTheme(t);
                  }}
                >
                  <option value="system">{s.appearance.system}</option>
                  <option value="light">{s.appearance.light}</option>
                  <option value="dark">{s.appearance.dark}</option>
                </select>
              </div>
            </div>
          </section>
        </Slot>

        <Slot id="updates" show={show}>
          {update && (
            <UpdatesPanel
              update={update}
              busyReason={updateBusyReason}
              onCheck={onUpdateCheck}
              onDownload={onUpdateDownload}
              onSetPrefs={onUpdatePrefs}
              onRestart={onUpdateRestart}
            />
          )}
        </Slot>

        <Slot id="library" show={show}>
          <section className="panel" aria-label={s.library.title}>
            <h2 className="panel__title">{s.library.title}</h2>
            <div className="field">
              <div className="field__label">
                <span>{s.library.pathLabel}</span>
                <span className="field__hint ellipsis" title={libraryPath}>
                  {libraryPath}
                </span>
              </div>
              <div className="field__control">
                <button type="button" className="btn btn--small" onClick={() => onReveal(libraryPath)}>
                  <FolderIcon />
                {revealLabel}
                </button>
              </div>
            </div>
            {(protection.protected || protection.can_protect) && (
              <div className="field">
                <label className="field__label" htmlFor="protect-library">
                  <span>{s.library.protect}</span>
                  <span className="field__hint">
                    {protectError ??
                      (protecting
                        ? protection.protected
                          ? s.library.unprotectConfirm
                          : s.library.protectConfirm
                        : protection.protected
                          ? s.library.protectedHint
                          : s.library.protectHint)}
                  </span>
                </label>
                <div className="field__control">
                  {protecting ? (
                    <span
                      className="confirm"
                      role="alertdialog"
                      aria-label={protection.protected ? s.library.unprotectConfirm : s.library.protectConfirm}
                    >
                      <button
                        type="button"
                        className="btn btn--small btn--primary"
                        disabled={busy === "protect"}
                        onClick={() =>
                          void run("protect", () =>
                            // on success Lake is starting again; a refusal is a sentence to show
                            (protection.protected ? onUnprotect : onProtect)().catch((e: unknown) => {
                              setProtectError(errorMessage(e));
                              setProtecting(false);
                            }),
                          )
                        }
                      >
                        {protection.protected ? s.library.unprotectYes : s.library.protectYes}
                      </button>
                      <button type="button" className="btn btn--quiet btn--small" autoFocus onClick={() => setProtecting(false)}>
                        {s.library.protectNo}
                      </button>
                    </span>
                  ) : (
                    <input
                      id="protect-library"
                      type="checkbox"
                      className="switch"
                      checked={protection.protected}
                      onChange={() => {
                        setProtectError(null);
                        setProtecting(true);
                      }}
                    />
                  )}
                </div>
              </div>
            )}
            {protection.protected && (
              <LibraryKeys
                path={libraryPath}
                touchId={protection.touch_id === "on"}
                onChangePassphrase={onChangePassphrase}
                onRecoveryWords={onRecoveryWords}
              />
            )}
            {(protection.touch_id !== "unavailable" || protection.touch_id_why !== null) && (
              <label className="field">
                <span className="field__label">
                  <span>{s.library.touchId}</span>
                  <span className="field__hint">
                    {touchIdError ??
                      (protection.touch_id_why !== null ? s.library.touchIdNotNow(protection.touch_id_why) : s.library.touchIdHint)}
                  </span>
                </span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={protection.touch_id === "on"}
                  disabled={busy === "touchid" || protection.touch_id === "unavailable"}
                  onChange={(e) => {
                    const on = e.target.checked;
                    setTouchIdError(null);
                    void run("touchid", () => onTouchId(on).catch((err: unknown) => setTouchIdError(errorMessage(err))));
                  }}
                />
              </label>
            )}
            {!update && (
              <div className="field">
                <span className="field__hint">{s.library.version(version)}</span>
              </div>
            )}
          </section>
        </Slot>

        <Slot id="search" show={show}>
          <section className="panel" aria-label={s.search.title}>
            <h2 className="panel__title">{s.search.title}</h2>
            <label className="field">
              <span className="field__label">
                <span>{s.search.remember}</span>
                <span className="field__hint">{s.search.rememberHint}</span>
              </span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.search.remember}
                onChange={(e) => commit({ ...draft, search: { remember: e.target.checked } })}
              />
            </label>
            {searchesKept !== null && (
              <div className="field">
                <div className="field__label">
                  <span>{s.search.kept(searchesKept)}</span>
                </div>
                <div className="field__control">
                  <button type="button" className="btn btn--small" disabled={searchesKept === 0 || busy === "searches"} onClick={() => void run("searches", onClearSearches)}>
                    <TrashIcon />
                    {s.search.clear}
                  </button>
                </div>
              </div>
            )}
          </section>
        </Slot>

        <Slot id="maintenance" show={show}>
          <section className="panel" aria-label={s.maintenance.title}>
            <h2 className="panel__title">{s.maintenance.title}</h2>
            <div className="field">
              <div className="field__label">
                <span>{s.maintenance.reindex}</span>
                <span className="field__hint">{s.maintenance.reindexHint}</span>
              </div>
              <div className="field__control">
                {reindexResult && <span className="muted">{reindexResult}</span>}
                <button
                  type="button"
                  className="btn btn--small"
                  disabled={busy === "reindex"}
                  onClick={() =>
                    void run("reindex", async () => {
                      setReindexResult(null);
                      const n = await onReindex();
                      setReindexResult(s.maintenance.reindexed(n));
                    })
                  }
                >
                  <RefreshIcon />
                  {s.maintenance.reindex}
                </button>
              </div>
            </div>
            {trashCount !== null && (
              <div className="field">
                <div className="field__label">
                  <span>{s.maintenance.trash(trashCount)}</span>
                  <span className="field__hint">{s.maintenance.trashHint}</span>
                </div>
                <div className="field__control">
                  {emptying ? (
                    <span className="confirm" role="alertdialog" aria-label={s.maintenance.emptyTrashConfirm}>
                      <button
                        type="button"
                        className="btn btn--small btn--danger"
                        disabled={busy === "trash"}
                        onClick={() => void run("trash", async () => { await onEmptyTrash(); setEmptying(false); })}
                      >
                        {s.maintenance.emptyTrashYes}
                      </button>
                      <button type="button" className="btn btn--quiet btn--small" autoFocus onClick={() => setEmptying(false)}>
                        {s.maintenance.emptyTrashNo}
                      </button>
                    </span>
                  ) : (
                    <button type="button" className="btn btn--small" disabled={trashCount === 0} onClick={() => setEmptying(true)}>
                      <TrashIcon />
                      {s.maintenance.emptyTrash}
                    </button>
                  )}
                </div>
              </div>
            )}
          </section>
        </Slot>

        <Slot id="labels" show={show}>
          <section className="panel" aria-label={s.labels.title}>
            <h2 className="panel__title">{s.labels.title}</h2>
            <p className="panel__hint">{s.labels.hint}</p>
            <ul className="label-list">
              {labels.map((l) => (
                <li key={l.id} className="label-list__row">
                  <span className={`label-dot label-dot--${l.id}`} aria-hidden="true" />
                  <span className="label-list__name">{l.name}</span>
                  <span className="label-list__desc">{l.description}</span>
                  <span className="label-list__count mono">{l.count}</span>
                  {l.own ? (
                    <button
                      type="button"
                      className="btn btn--quiet btn--small"
                      title={s.labels.removeHint}
                      onClick={() => onRemoveLabel(l.id).catch((e) => setLabelError(errorMessage(e)))}
                    >
                      <TrashIcon />
                      {s.labels.remove}
                    </button>
                  ) : (
                    <span />
                  )}
                </li>
              ))}
            </ul>
            <form
              className="label-new"
              onSubmit={(e) => {
                e.preventDefault();
                setLabelError(null);
                onAddLabel(newLabel)
                  .then(() => setNewLabel(""))
                  .catch((err) => setLabelError(errorMessage(err)));
              }}
            >
              <input
                className="input"
                value={newLabel}
                aria-label={s.labels.newName}
                placeholder={s.labels.newName}
                onChange={(e) => setNewLabel(e.target.value)}
              />
              <button type="submit" className="btn btn--small" disabled={!newLabel.trim()}>
                <PlusIcon />
                {s.labels.add}
              </button>
              <span className="label-new__says" role={labelError ? "alert" : undefined}>
                {labelError ?? s.labels.newHint}
              </span>
            </form>
          </section>
        </Slot>

        <Slot id="speakers" show={show}>
          <section className="panel" aria-label={s.speakers.title}>
            <h2 className="panel__title">{s.speakers.title}</h2>
            <label className="field">
              <div className="field__label">
                <span>{s.speakers.enabled}</span>
                <span className="field__hint">{s.speakers.enabledHint}</span>
              </div>
              <input
                type="checkbox"
                className="switch"
                checked={draft.models.speakers}
                onChange={(e) => commit({ ...draft, models: { ...draft.models, speakers: e.target.checked } })}
              />
            </label>
            <div className="field field--stack">
              <div className="field__label">
                <span>{s.speakers.known}</span>
                <span className="field__hint">{voices.length ? s.speakers.knownHint : s.speakers.none}</span>
              </div>
              {voices.length > 0 && (
                <ul className="voices">
                  {voices.map((v) => (
                    <li key={v.id} className="voices__row">
                      <span className={v.me ? "voices__name voices__name--me" : "voices__name"}>{v.me ? s.speakers.me : v.name}</span>
                      <span className="faint">{s.speakers.recordings(v.samples)}</span>
                      {forgetting === v.id ? (
                        <span className="confirm" role="alertdialog" aria-label={s.speakers.forgetConfirm(v.me ? s.speakers.me : v.name)}>
                          <button
                            type="button"
                            className="btn btn--small btn--danger"
                            disabled={busy === `forget:${v.id}`}
                            onClick={() => void run(`forget:${v.id}`, async () => { await onForgetVoice(v.id); setForgetting(null); })}
                          >
                            {s.speakers.forget}
                          </button>
                          <button type="button" className="btn btn--quiet btn--small" autoFocus onClick={() => setForgetting(null)}>
                            {s.speakers.keep}
                          </button>
                        </span>
                      ) : (
                        <button type="button" className="btn btn--quiet btn--small" onClick={() => setForgetting(v.id)}>
                          <TrashIcon />
                          {s.speakers.forget}
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </section>
        </Slot>

        <Slot id="models" show={show}>
          <section className="panel" aria-label={s.models.title}>
            <h2 className="panel__title">{s.models.title}</h2>
            <label className="field">
              <span className="field__label">
                <span>{s.models.cleanAudio}</span>
                <span className="field__hint">{s.models.cleanAudioHint}</span>
              </span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.audio.clean}
                onChange={(e) => commit({ ...draft, audio: { ...draft.audio, clean: e.target.checked } })}
              />
            </label>
            {models.map((m) => {
              const isDefault =
                m.spec.id === config.models.transcriber ||
                m.spec.id === config.models.vad ||
                (config.models.speakers && m.spec.kind.startsWith("diarize"));
              const downloading = downloadingId === m.spec.id;
              const stage = modelStage(modelProgress ?? { done: 0, total: 0 });
              return (
                <div className="field" key={m.spec.id}>
                  <div className="field__label">
                    <span>
                      {m.spec.name}
                      {isDefault && (
                        <>
                          {" "}
                          <span className="chip">{s.models.default}</span>
                        </>
                      )}
                    </span>
                    <span className="model-row__meta">
                      {m.spec.kind} · {s.models.size(formatMB(m.spec.size))}
                    </span>
                  </div>
                  <div className="field__control">
                    {m.installed ? (
                      <span className="badge">{s.models.installed}</span>
                    ) : downloading && modelProgress ? (
                      <div className="model-row__progress">
                        <span className="mono faint">
                          {stage.stage === "starting" ? s.models.downloading
                            : stage.stage === "checking" ? s.models.checking(formatPercent(stage.fraction))
                            : stage.stage === "unpacking" ? s.models.unpacking(formatPercent(stage.fraction))
                            : `${formatMB(modelProgress.done)} / ${formatMB(modelProgress.total)}`}
                        </span>
                        <div className="progress" style={{ width: "100%" }}>
                          <div
                            key={stage.stage}
                            className="progress__fill"
                            style={{ width: `${formatPercent(stage.fraction)}%` }}
                          />
                        </div>
                      </div>
                    ) : (
                      <button
                        type="button"
                        className="btn btn--small"
                        disabled={busy === `model:${m.spec.id}` || downloadingId !== null}
                        onClick={() => void run(`model:${m.spec.id}`, () => onPullModel(m.spec.id))}
                      >
                        <ImportIcon />
                      {s.models.download}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </section>
        </Slot>

        <Slot id="export" show={show}>
          <section className="panel" aria-label={s.export.title}>
            <h2 className="panel__title">{s.export.title}</h2>
            <label className="field">
              <span className="field__label">{s.export.enabled}</span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.export.enabled}
                onChange={(e) => commit({ ...draft, export: { ...draft.export, enabled: e.target.checked } })}
              />
            </label>
            <div className="field">
              <div className="field__label">
                <span>{s.export.folder}</span>
                <span className="field__hint ellipsis" title={draft.export.path}>
                  {draft.export.path || s.export.noFolder}
                </span>
              </div>
              <div className="field__control">
                <button
                  type="button"
                  className="btn btn--small"
                  disabled={busy === "folder"}
                  onClick={() =>
                    void run("folder", async () => {
                      const path = await onPickFolder();
                      if (path) commit({ ...draft, export: { ...draft.export, path } });
                    })
                  }
                >
                  <FolderIcon />
                {s.export.choose}
                </button>
              </div>
            </div>
            <label className="field">
              <span className="field__label">{s.export.subfolder}</span>
              <input
                className="input"
                value={draft.export.folder}
                onChange={(e) => setDraft({ ...draft, export: { ...draft.export, folder: e.target.value } })}
                onBlur={flush}
                onKeyDown={blurOnEnter}
              />
            </label>
            <label className="field">
              <span className="field__label">{s.export.template}</span>
              <select
                className="select"
                value={draft.export.template}
                onChange={(e) => commit({ ...draft, export: { ...draft.export, template: e.target.value as ExportTemplate } })}
              >
                <option value="obsidian">{s.export.templateObsidian}</option>
                <option value="markdown">{s.export.templateMarkdown}</option>
              </select>
            </label>
            <label className="field">
              <span className="field__label">{s.export.attachAudio}</span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.export.attach_audio}
                onChange={(e) => commit({ ...draft, export: { ...draft.export, attach_audio: e.target.checked } })}
              />
            </label>
            <div className="panel__footer">
              <button
                type="button"
                className="btn btn--small"
                disabled={busy === "export"}
                onClick={() =>
                  void run("export", async () => {
                    setExportResult(null);
                    const n = await onExportAll();
                    setExportResult(s.export.exported(n));
                  })
                }
              >
                <ExportIcon />
                {s.export.exportAll}
              </button>
              {exportResult && <span className="muted">{exportResult}</span>}
            </div>
          </section>
        </Slot>

        <Slot id="connections" show={show}>
          {connections}
        </Slot>
      </div>
    </div>
  );
}
