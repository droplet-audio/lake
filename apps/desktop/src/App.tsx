import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { apiReady } from "./api";
import type {
  Config,
  KnownVoice,
  LakeApi,
  LibraryInfo,
  Memory,
  MemoryDetail,
  MemorySummary,
  ModelProgressEvent,
  ModelStatus,
  ProgressEvent,
  RecordingStatus,
  RuleActivity,
  SearchHit,
  Status,
  LoginItem,
  UpdateChannel,
  UpdateInfo,
} from "./api/types";
import { Detail } from "./components/Detail";
import { Divider } from "./components/Divider";
import { Droplet } from "./components/Droplet";
import { DropOverlay, EmptyState } from "./components/EmptyState";
import { MemoryList, type RowItem } from "./components/MemoryList";
import { ModelCard } from "./components/ModelCard";
import type { PlayerHandle } from "./components/Player";
import { Rail, type View } from "./components/Rail";
import { SearchField } from "./components/SearchField";
import { Settings } from "./components/Settings";
import { StatusPill } from "./components/StatusPill";
import { Rules } from "./components/Rules";
import { Today } from "./components/Today";
import { UpdateChip } from "./components/UpdateChip";
import { UpdatePrompt } from "./components/UpdatePrompt";
import { dayKey, errorMessage, formatDuration, weekday } from "./lib/format";
import {
  DEFAULT_LAYOUT, LIST_MAX, LIST_MIN, RAIL_MAX, RAIL_MIN_OPEN,
  clampList, clampRail, loadLayout, railWidth, saveLayout, type Layout,
} from "./lib/layout";
import { doneForYou, latestDay, needsYou, type NeedInput } from "./lib/today";
import { currentPlatform } from "./lib/platform";
import { useEvent } from "./lib/useEvent";
import { strings } from "./strings";
import { ContextMenu, type MenuEntry } from "./components/ContextMenu";
import { ChevronIcon } from "./components/Icons";
import { menuFor } from "./lib/menu";

export default function App() {
  const [api, setApi] = useState<LakeApi | null>(null);
  useEffect(() => {
    apiReady.then(setApi);
  }, []);
  return api ? <Shell api={api} /> : null;
}

function isEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

/** Opening a memory from a view that has no list lands on the timeline. */
const withList = (v: View): View => (v.kind === "timeline" || v.kind === "label" ? v : { kind: "timeline" });

function Shell({ api }: { api: LakeApi }) {
  const platform = useMemo(() => currentPlatform(), []);
  const [info, setInfo] = useState<LibraryInfo | null>(null);
  const [status, setStatus] = useState<Status>({ state: "ready" });
  const [memories, setMemories] = useState<MemorySummary[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [models, setModels] = useState<ModelStatus[]>([]);
  const [modelProgress, setModelProgress] = useState<ModelProgressEvent | null>(null);
  const [progress, setProgress] = useState<Record<string, ProgressEvent>>({});
  const [view, setView] = useState<View>({ kind: "today" });
  const [layout, setLayoutState] = useState<Layout>(loadLayout);
  const setLayout = useCallback((patch: Partial<Layout>) => {
    setLayoutState((cur) => {
      const next = { ...cur, ...patch };
      saveLayout(next);
      return next;
    });
  }, []);
  // What the newest day's memories hold and what rules did, read once the Today view asks for it.
  const [dayDetails, setDayDetails] = useState<{ sig: string; inputs: NeedInput[]; ran: RuleActivity[] } | null>(null);
  const [ruleTitles, setRuleTitles] = useState<ReadonlyMap<string, string>>(() => new Map());
  // What rules did to the open memory.
  const [ran, setRan] = useState<{ id: string; items: RuleActivity[] } | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<MemoryDetail | null>(null);
  const [detailTick, setDetailTick] = useState(0);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<{ q: string; items: SearchHit[] } | null>(null);
  // A notice is either sticky (an error) or transient: gone when the worker goes idle.
  const [notice, setNoticeState] = useState<{ text: string; transient: boolean } | null>(null);
  const setNotice = useCallback((text: string | null, transient = false) => {
    setNoticeState(text ? { text, transient } : null);
  }, []);
  const [dropActive, setDropActive] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [recording, setRecording] = useState<RecordingStatus>({ state: "idle" });
  const [recordLevels, setRecordLevels] = useState<number[]>([]);
  const [recordBusy, setRecordBusy] = useState(false);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [loginItem, setLoginItem] = useState<LoginItem | null>(null);
  const [dropletConnected, setDropletConnected] = useState<boolean | null>(null);
  // USB could not be asked at all: the rail shows a red dot, not "not connected"
  const [dropletError, setDropletError] = useState(false);

  const searchRef = useRef<HTMLInputElement>(null);
  const player = useRef<PlayerHandle | null>(null);
  const selectedRef = useRef<string | null>(null);
  const orderedRef = useRef<string[]>([]);
  const statusRef = useRef<Status>({ state: "ready" });
  const refreshTimer = useRef(0);

  const fail = useCallback((e: unknown) => setNotice(errorMessage(e)), [setNotice]);

  // ---------- loading ----------

  const refresh = useCallback(
    () =>
      Promise.all([api.libraryInfo(), api.listMemories()])
        .then(([i, list]) => {
          setInfo(i);
          setStatus(i.status);
          setMemories(list);
          setLoaded(true);
        })
        .catch(fail),
    [api, fail],
  );

  const scheduleRefresh = useCallback(() => {
    window.clearTimeout(refreshTimer.current);
    refreshTimer.current = window.setTimeout(() => void refresh(), 150);
  }, [refresh]);

  const loadModels = useCallback(() => {
    api.modelsStatus().then(setModels).catch(fail);
  }, [api, fail]);

  useEffect(() => {
    void refresh();
    loadModels();
    api.recordingState().then(setRecording).catch(fail);
    api.updateInfo().then(setUpdate).catch(fail);
    api.loginItem().then(setLoginItem).catch(fail);
    // the sidebar says whether a Droplet is plugged in without the tab being open
    api.devicePresent().then(setDropletConnected).catch(() => setDropletError(true));
    return () => window.clearTimeout(refreshTimer.current);
  }, [api, refresh, loadModels, fail]);

  // ---------- derived ----------

  const byId = useMemo(() => new Map(memories.map((m) => [m.id, m])), [memories]);
  const trimmedQuery = query.trim();
  const searching = trimmedQuery !== "";
  const searchPending = searching && (!hits || hits.q !== trimmedQuery);
  // A selection only counts while the memory is still in the library.
  const activeId = selectedId && byId.has(selectedId) ? selectedId : null;

  const rows: RowItem[] = useMemo(() => {
    if (searching) {
      // The last result set stays visible while a newer query is in flight.
      const out: RowItem[] = [];
      for (const h of hits?.items ?? []) {
        const m = byId.get(h.id);
        if (m) out.push({ memory: m, snippet: h.snippet });
      }
      return out;
    }
    const filtered = view.kind === "label" ? memories.filter((m) => m.labels.includes(view.id)) : memories;
    return filtered.map((memory) => ({ memory }));
  }, [searching, hits, byId, memories, view]);

  useEffect(() => {
    orderedRef.current = rows.map((r) => r.memory.id);
  }, [rows]);

  useEffect(() => {
    selectedRef.current = activeId;
  }, [activeId]);

  useEffect(() => {
    statusRef.current = status;
  }, [status]);

  const needsModel = status.state === "attention" && status.action === "download-model";
  const transcriberId = info?.config.models.transcriber;
  const transcriberSpec = models.find((m) => m.spec.id === transcriberId)?.spec;
  const routerId = info?.config.models.router;
  const routerModel = models.find((m) => m.spec.id === routerId);

  // ---------- selection and detail ----------

  useEffect(() => {
    if (!activeId) return;
    const req = { live: true };
    api
      .getMemory(activeId)
      .then((d) => {
        if (req.live) setDetail(d);
        // A label click may follow: have the sorting model ready for it.
        if (d.transcript) api.warmRouter().catch(() => undefined);
      })
      .catch((e: unknown) => {
        if (req.live) fail(e);
      });
    return () => {
      req.live = false;
    };
  }, [api, activeId, detailTick, fail]);

  const currentDetail = detail && detail.memory.id === activeId ? detail : null;

  const select = useCallback((id: string) => {
    setSelectedId(id);
    setView(withList);
  }, []);

  // ---------- search ----------

  useEffect(() => {
    if (!trimmedQuery) return;
    const req = { live: true };
    const t = window.setTimeout(() => {
      api
        .search(trimmedQuery)
        .then((items) => {
          if (req.live) setHits({ q: trimmedQuery, items });
        })
        .catch((e: unknown) => {
          if (req.live) fail(e);
        });
    }, 120);
    return () => {
      req.live = false;
      window.clearTimeout(t);
    };
  }, [api, trimmedQuery, fail]);

  // ---------- actions ----------

  const importPaths = useCallback(
    async (paths: string[]) => {
      try {
        const n = await api.importPaths(paths);
        if (n === 0) setNotice(strings.notice.nothingImported);
        await refresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, refresh, fail, setNotice],
  );

  const onImport = useCallback(async () => {
    try {
      const paths = await api.pickAudioFiles();
      if (paths.length > 0) await importPaths(paths);
    } catch (e) {
      fail(e);
    }
  }, [api, importPaths, fail]);

  const recordingRef = useRef<RecordingStatus>({ state: "idle" });
  useEffect(() => {
    recordingRef.current = recording;
  }, [recording]);

  const toggleRecord = useCallback(async () => {
    if (recordBusy) return;
    setRecordBusy(true);
    try {
      const st = recordingRef.current.state;
      if (st === "recording" || st === "starting") {
        const r = await api.stopRecording();
        setRecording({ state: "idle" });
        setRecordLevels([]);
        if (st === "recording") {
          setNotice(r.imported ? strings.notice.recordingSaved(formatDuration(r.duration_ms)) : strings.notice.recordingTooShort, true);
        }
        scheduleRefresh();
      } else {
        // show the take at once; the host confirms when audio is flowing
        setRecording({ state: "starting" });
        setRecordLevels([]);
        setView(withList);
        const s = await api.startRecording();
        setRecording((cur) => (cur.state === "starting" ? s : cur));
      }
    } catch (e) {
      setRecording({ state: "idle" });
      fail(e);
    } finally {
      setRecordBusy(false);
    }
  }, [api, recordBusy, scheduleRefresh, fail, setNotice]);

  // Hovering Record looks the microphone up so the click only has to open it.
  const primedAt = useRef(0);
  const primeRecord = useCallback(() => {
    const now = Date.now();
    if (now - primedAt.current < 2000) return;
    primedAt.current = now;
    api.primeRecording().catch(() => undefined);
  }, [api]);

  // A model download runs once: while one is under way every "download"
  // control is disabled, and a repeat request is ignored (the backend also
  // joins a second request to the running download).
  const modelDownloading = !!modelProgress && !modelProgress.finished && !modelProgress.error;
  const pullModel = useCallback(
    async (id: string) => {
      if (modelDownloading) return;
      setActionBusy(true);
      try {
        setModelProgress({ id, done: 0, total: 0 });
        await api.pullModel(id);
      } catch (e) {
        setModelProgress(null);
        fail(e);
      } finally {
        setActionBusy(false);
      }
    },
    [api, fail, modelDownloading],
  );

  const onStatusAction = useCallback(
    (action: string) => {
      if ((action === "download-model" || action === "retry-model") && transcriberId) void pullModel(transcriberId);
      if (action === "download-router" && routerId) void pullModel(routerId);
    },
    [pullModel, transcriberId, routerId],
  );

  const reveal = useCallback((path: string) => api.reveal(path).catch(fail), [api, fail]);

  // Lake's own right-click menu, in place of the webview's Reload and Inspect.
  const [menu, setMenu] = useState<{ x: number; y: number; entries: MenuEntry[] } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  useEffect(() => {
    const onContextMenu = (e: MouseEvent) => {
      const el = e.target instanceof Element ? e.target : null;
      const picked = window.getSelection()?.toString() ?? "";
      const id = el?.closest<HTMLElement>("[data-memory]")?.dataset.memory;
      const memory = id ? memories.find((m) => m.id === id) : undefined;
      const items = menuFor({
        editable: !!el?.closest("input, textarea, [contenteditable=true]"),
        selection: picked.trim() !== "",
        memory: !!memory,
      });
      if (items === null) return;
      e.preventDefault();
      const copy = (text: string) => void navigator.clipboard.writeText(text).catch(fail);
      const entries = items.map((item): MenuEntry =>
        item === "copy" ? { id: item, label: strings.menu.copy, run: () => copy(picked) }
        : item === "open" ? { id: item, label: strings.menu.open, run: () => select(memory!.id) }
        : item === "copyTitle" ? { id: item, label: strings.menu.copyTitle, run: () => copy(memory!.title) }
        : { id: item, label: strings.sidebar.showIn[platform], run: () => void reveal(memory!.dir) },
      );
      setMenu(entries.length > 0 ? { x: e.clientX, y: e.clientY, entries } : null);
    };
    document.addEventListener("contextmenu", onContextMenu);
    return () => document.removeEventListener("contextmenu", onContextMenu);
  }, [memories, platform, select, reveal, fail]);

  const setTitle = useCallback(
    async (id: string, title: string) => {
      try {
        const m = await api.setTitle(id, title);
        setDetail((d) => (d && d.memory.id === id ? { ...d, memory: m } : d));
        scheduleRefresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, scheduleRefresh, fail],
  );

  const [voices, setVoices] = useState<KnownVoice[]>([]);
  const refreshVoices = useCallback(() => {
    api.knownVoices().then(setVoices).catch(() => undefined);
  }, [api]);
  useEffect(refreshVoices, [refreshVoices]);

  // Errors surface in the naming popover, so these rethrow.
  const nameSpeaker = useCallback(
    async (id: string, speaker: string, name: string) => {
      const d = await api.nameSpeaker(id, speaker, name);
      setDetail((cur) => (cur && cur.memory.id === id ? d : cur));
      scheduleRefresh();
      refreshVoices();
    },
    [api, scheduleRefresh, refreshVoices],
  );

  const renameVoice = useCallback(
    async (voice: string, name: string) => {
      await api.renameVoice(voice, name);
      setDetailTick((t) => t + 1);
      scheduleRefresh();
      refreshVoices();
    },
    [api, scheduleRefresh, refreshVoices],
  );

  const forgetVoice = useCallback(
    async (voice: string) => {
      try {
        await api.forgetVoice(voice);
        refreshVoices();
        scheduleRefresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, refreshVoices, scheduleRefresh, fail],
  );

  const setLabel = useCallback(
    async (id: string, label: string, on: boolean | null) => {
      try {
        const m = await api.setLabel(id, label, on);
        setDetail((d) => (d && d.memory.id === id ? { ...d, memory: m } : d));
        scheduleRefresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, scheduleRefresh, fail],
  );

  const deleteMemory = useCallback(
    async (id: string) => {
      const ids = orderedRef.current;
      const i = ids.indexOf(id);
      const next = ids[i + 1] ?? ids[i - 1] ?? null;
      try {
        await api.deleteMemory(id);
        setSelectedId(next);
        await refresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, refresh, fail],
  );

  const resume = useCallback(
    async (id: string) => {
      try {
        await api.resumeMemory(id);
        scheduleRefresh();
      } catch (e) {
        fail(e);
      }
    },
    [api, scheduleRefresh, fail],
  );

  const saveConfig = useCallback(
    async (config: Config) => {
      try {
        const saved = await api.setConfig(config);
        setInfo((i) => (i ? { ...i, config: saved } : i));
        scheduleRefresh();
      } catch (e) {
        fail(e);
        throw e;
      }
    },
    [api, scheduleRefresh, fail],
  );

  const exportAll = useCallback(async () => {
    try {
      return await api.exportAll();
    } catch (e) {
      fail(e);
      throw e;
    }
  }, [api, fail]);

  const reindex = useCallback(async () => {
    try {
      const n = await api.reindex();
      scheduleRefresh();
      return n;
    } catch (e) {
      fail(e);
      throw e;
    }
  }, [api, scheduleRefresh, fail]);

  // ---------- host events ----------

  useEvent(api.onStatus, (s) => {
    // Leaving the working state means the list changed underneath us.
    if (statusRef.current.state === "working" && s.state !== "working") {
      scheduleRefresh();
      setNoticeState((n) => (n?.transient ? null : n));
    }
    setStatus(s);
  });
  useEvent(api.onProgress, (p) => setProgress((prev) => ({ ...prev, [p.memory_id]: p })));
  useEvent(api.onRecording, (s) => {
    if (s.state === "failed") {
      setRecording({ state: "idle" });
      setRecordLevels([]);
      setNotice(s.message);
      return;
    }
    if (s.state === "recording") setRecordLevels((prev) => [...prev.slice(-79), s.level]);
    else if (s.state === "idle") setRecordLevels([]);
    setRecording(s);
  });
  useEvent(api.onMemoryUpdated, (id) => {
    scheduleRefresh();
    if (!id || id === selectedRef.current) {
      setDetailTick((t) => t + 1);
      // a finished memory may have taught Lake the wearer's voice
      refreshVoices();
    }
  });
  // The same audio again is the same memory: show it instead of adding a copy.
  useEvent(api.onImportDuplicate, (e) => {
    setNotice(strings.notice.alreadyInLibrary(e.name), true);
    select(e.id);
  });
  useEvent(api.onModelProgress, (p) => {
    setModelProgress(p);
    if (p.finished || p.error) {
      loadModels();
      scheduleRefresh();
    }
    // One click on first run gets both models: the sorting model follows the speech model.
    if (p.finished && !p.error && p.id === transcriberId && routerId && routerModel && !routerModel.installed) {
      setModelProgress({ id: routerId, done: 0, total: 0 });
      api.pullModel(routerId).catch((e: unknown) => {
        setModelProgress(null);
        fail(e);
      });
    }
  });
  useEvent(api.onModelsChanged, () => {
    loadModels();
    scheduleRefresh();
  });
  useEvent(api.onUpdate, setUpdate);
  useEvent(
    api.onDevicePresent,
    useCallback((present: boolean) => {
      setDropletError(false);
      setDropletConnected(present);
    }, []),
  );

  // ---------- updates ----------

  // Lake never restarts in the middle of something; the backend refuses too.
  const updateBusyReason =
    recording.state !== "idle" ? strings.update.busyRecording
    : status.state === "working" ? strings.update.busyImporting
    : modelDownloading ? strings.update.busyModel
    : null;

  const updateCheck = useCallback(async () => {
    try {
      setUpdate(await api.updateCheck());
    } catch (e) {
      fail(e);
    }
  }, [api, fail]);

  const updateDownload = useCallback(async () => {
    try {
      setUpdate(await api.updateDownload());
    } catch (e) {
      fail(e);
    }
  }, [api, fail]);

  const updatePrefs = useCallback(
    async (prefs: { auto?: boolean; channel?: UpdateChannel }) => {
      try {
        setUpdate(await api.updateSetPrefs(prefs));
      } catch (e) {
        fail(e);
      }
    },
    [api, fail],
  );

  const changeLoginItem = useCallback(
    async (enabled: boolean) => {
      try {
        setLoginItem(await api.setLoginItem(enabled));
      } catch (e) {
        fail(e);
        // show what the system really holds, not what was asked for
        api.loginItem().then(setLoginItem).catch(() => {});
      }
    },
    [api, fail],
  );

  const updateRestart = useCallback(() => {
    api.updateRestart().catch(fail);
  }, [api, fail]);

  const askAboutUpdates =
    update !== null && update.supported && update.consent === "ask" && update.auto === null;

  useEvent(api.onDragDrop, (e) => {
    if (e.type === "enter" || e.type === "over") setDropActive(true);
    else if (e.type === "leave") setDropActive(false);
    else {
      setDropActive(false);
      if (e.paths.length > 0) void importPaths(e.paths);
    }
  });

  // ---------- today ----------

  const today = useMemo(() => latestDay(memories, dayKey), [memories]);
  const dayMemories = useMemo(() => memories.filter((m) => dayKey(m.when) === today), [memories, today]);
  // Reading every memory of the day again is only worth it when one of them changed.
  const daySig = dayMemories.map((m) => `${m.id}:${m.status}:${m.labels.join("+")}:${m.people.join("+")}`).join("|");
  const dayRef = useRef(dayMemories);
  useEffect(() => {
    dayRef.current = dayMemories;
  }, [dayMemories]);
  useEffect(() => {
    if (view.kind !== "today") return;
    const req = { live: true };
    const list = dayRef.current;
    Promise.all(
      list.map(async (m): Promise<NeedInput> => {
        const bare: NeedInput = { id: m.id, status: m.status, actions: [], needs: [], done: [] };
        if (m.status !== "done") return bare;
        // one memory that cannot be read must not hide the rest of the day
        const d = await api.getMemory(m.id).catch(() => null);
        if (!d) return bare;
        return { ...bare, actions: d.memory.actions, needs: d.memory.needs ?? [], done: Object.keys(d.memory.done ?? {}) };
      }),
    ).then(async (inputs) => {
      // a day's worth and more: what is about another day is dropped below
      const all = await api.ruleActivity(null, 200).catch(() => []);
      if (req.live) setDayDetails({ sig: daySig, inputs, ran: doneForYou(all, new Set(list.map((m) => m.id))) });
    });
    api
      .listRules()
      .then((l) => req.live && setRuleTitles(new Map(l.rules.map((r) => [r.id, r.title]))))
      .catch(() => undefined);
    return () => {
      req.live = false;
    };
  }, [api, view.kind, daySig, detailTick]);
  const needsReady = dayDetails?.sig === daySig;
  const needs = useMemo(() => needsYou(dayDetails?.inputs ?? []), [dayDetails]);

  // ---------- to-dos and rules ----------

  const applied = useCallback((m: Memory) => {
    setDetail((d) => (d && d.memory.id === m.id ? { ...d, memory: m } : d));
    setDetailTick((t) => t + 1);
  }, []);
  const setDone = useCallback(
    (id: string, todo: string, on: boolean) => void api.setDone(id, todo, on).then(applied).catch(fail),
    [api, applied, fail],
  );
  const undoRule = useCallback(
    (id: string, rule: string) =>
      void api
        .undoRule(id, rule)
        .then((m) => {
          applied(m);
          scheduleRefresh();
        })
        .catch(fail),
    [api, applied, scheduleRefresh, fail],
  );
  useEffect(() => {
    if (!selectedId) return;
    const req = { live: true };
    api
      .ruleActivity(selectedId, 20)
      .then((items) => req.live && setRan({ id: selectedId, items }))
      .catch(() => undefined);
    return () => {
      req.live = false;
    };
  }, [api, selectedId, detailTick]);

  // ---------- keyboard ----------

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        // the search field lives above the list
        setView(withList);
        window.setTimeout(() => {
          searchRef.current?.focus();
          searchRef.current?.select();
        }, 0);
        return;
      }
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const target = e.target;
      if (isEditable(target)) return;
      const ids = orderedRef.current;
      const move = (delta: number) => {
        if (ids.length === 0) return;
        const i = selectedRef.current ? ids.indexOf(selectedRef.current) : -1;
        const next = i < 0 ? (delta > 0 ? 0 : ids.length - 1) : Math.max(0, Math.min(ids.length - 1, i + delta));
        select(ids[next]);
      };
      if (e.key === "r") {
        e.preventDefault();
        void toggleRecord();
      } else if (e.key === "j" || e.key === "ArrowDown") {
        e.preventDefault();
        move(1);
      } else if (e.key === "k" || e.key === "ArrowUp") {
        e.preventDefault();
        move(-1);
      } else if (e.key === " ") {
        const el = target instanceof HTMLElement ? target : null;
        const tag = el?.tagName ?? "";
        if (tag === "BUTTON" || tag === "A" || el?.getAttribute("role") === "slider") return;
        e.preventDefault();
        player.current?.toggle();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [select, toggleRecord]);

  // ---------- render ----------

  const libraryEmpty = loaded && memories.length === 0;
  const selectedSummary = activeId ? byId.get(activeId) : undefined;
  const collapsed = !layout.railOpen;

  // The first-run card stays up while the sorting model follows the speech model.
  const routerDownloading = modelDownloading && !!routerId && modelProgress?.id === routerId;
  const modelCard = (needsModel || routerDownloading) && (
    <ModelCard
      spec={transcriberSpec}
      routerSpec={routerModel && !routerModel.installed ? routerModel.spec : undefined}
      progress={modelProgress}
      busy={actionBusy || modelDownloading}
      onDownload={() => {
        if (transcriberId) void pullModel(transcriberId);
      }}
    />
  );

  // Labels beyond Lake's four wear one of six colours; which one is the library's to say.
  const labelNames = useMemo(() => new Map((info?.labels ?? []).map((l) => [l.id, l.name])), [info]);
  const labelColors = useMemo(
    () =>
      (info?.labels ?? [])
        .filter((l) => l.color > 0)
        .map((l) => `.label-dot--${CSS.escape(l.id)}, .label-toggle--${CSS.escape(l.id)} { --label: var(--label-own-${l.color}); }`)
        .join("\n"),
    [info],
  );

  const listPane = (
    <section className="listpane" style={{ width: layout.list }}>
      <header className="listpane__head">
        <SearchField query={query} onQueryChange={setQuery} searchRef={searchRef} platform={platform} />
      </header>
      <div className="list">
      {modelCard}
      {rows.length === 0 ? (
        <div className="list__note">
          {searching
            ? searchPending ? null : strings.list.noResults(trimmedQuery)
            : view.kind === "label" ? strings.list.noneWithLabel : null}
        </div>
      ) : (
        <MemoryList rows={rows} grouped={!searching} selectedId={activeId} progress={progress} labelNames={labelNames} onSelect={select} />
      )}
      </div>
    </section>
  );

  const settingsPane = info && (
    <section className="detail">
        <Settings
          config={info.config}
          labels={info.labels}
          onAddLabel={(name) => api.addLabel(name).then(() => refresh())}
          onRemoveLabel={(id) => api.removeLabel(id).then(() => refresh())}
          libraryPath={info.path}
          version={info.version}
          models={models}
          modelProgress={modelProgress}
          revealLabel={strings.sidebar.showIn[platform]}
          onSave={saveConfig}
          onReveal={reveal}
          onPickFolder={() => api.pickFolder()}
          onExportAll={exportAll}
          onPullModel={pullModel}
          onReindex={reindex}
          update={update}
          updateBusyReason={updateBusyReason}
          onUpdateCheck={updateCheck}
          onUpdateDownload={updateDownload}
          onUpdatePrefs={updatePrefs}
          onUpdateRestart={updateRestart}
          loginItem={loginItem}
          onLoginItem={changeLoginItem}
          voices={voices}
          onForgetVoice={forgetVoice}
        />
    </section>
  );

  const detailPane = (
    <section className="detail">
      {currentDetail ? (
        <Detail
          key={currentDetail.memory.id}
          detail={currentDetail}
          summary={selectedSummary}
          labels={info?.labels ?? []}
          models={models}
          audioUrl={api.audioUrl}
          playbackAudio={api.playbackAudio}
          player={player}
          onSetTitle={setTitle}
          onSetLabel={setLabel}
          voices={voices}
          onNameSpeaker={nameSpeaker}
          onRenameVoice={renameVoice}
          onDelete={deleteMemory}
          onResume={resume}
          onReveal={reveal}
          onDone={setDone}
          ran={ran?.id === currentDetail.memory.id ? ran.items : []}
          onUndoRule={undoRule}
        />
      ) : (
        !activeId && <div className="detail__placeholder">{strings.detail.placeholder}</div>
      )}
    </section>
  );

  // every page's name sits in the same place, in the bar above it
  const pageTitle =
    view.kind === "droplet" ? strings.droplet.title
    : view.kind === "settings" ? strings.settings.title
    : view.kind === "rules" ? strings.rules.title
    : view.kind === "label" ? (strings.labelPlural[view.id] ?? info?.labels.find((l) => l.id === view.id)?.name ?? strings.sidebar.timeline)
    : view.kind === "timeline" ? strings.sidebar.timeline
    : today ? strings.today.title(weekday(today))
    : strings.rail.today;

  const body =
    view.kind === "droplet" ? (
      <section className="device-pane">
        <Droplet api={api} onConnected={setDropletConnected} />
      </section>
    ) : view.kind === "settings" ? (
      settingsPane
    ) : view.kind === "rules" ? (
      <section className="today-pane">
        <Rules api={api} labels={info?.labels ?? []} onReveal={reveal} onError={fail} onLabelsChanged={refresh} />
      </section>
    ) : libraryEmpty && !searching ? (
      <section className="empty-pane">
        {modelCard}
        <EmptyState onRecord={() => void toggleRecord()} onPrimeRecord={primeRecord} onImport={() => void onImport()} />
      </section>
    ) : view.kind === "today" && today ? (
      <section className="today-pane">
        {modelCard}
        <Today
          day={today}
          memories={dayMemories}
          labels={info?.labels ?? []}
          needs={needs}
          needsReady={needsReady}
          onOpen={select}
          ran={dayDetails?.ran ?? []}
          ruleTitles={ruleTitles}
          onDone={(id, text) => setDone(id, text, true)}
          onUndo={undoRule}
          onResume={(id) => void resume(id)}
        />
      </section>
    ) : (
      <>
        {listPane}
        <Divider
          label={strings.rail.resizeList}
          value={layout.list}
          min={LIST_MIN}
          max={LIST_MAX}
          clamp={clampList}
          onChange={(list) => setLayout({ list })}
          onReset={() => setLayout({ list: DEFAULT_LAYOUT.list })}
        />
        {detailPane}
      </>
    );

  return (
    <div className="app">
      {labelColors && <style>{labelColors}</style>}
      {notice ? (
        <div className="notice" role={notice.transient ? "status" : "alert"}>
          <span className="notice__text">{notice.text}</span>
          <button type="button" className="btn btn--quiet btn--small" onClick={() => setNotice(null)}>
            {strings.notice.dismiss}
          </button>
        </div>
      ) : askAboutUpdates ? (
        <UpdatePrompt host={update.feed_host ?? strings.update.theServer} onAnswer={(auto) => void updatePrefs({ auto })} />
      ) : (
        <div />
      )}
      <div className="shell">
        <div className="shell__rail" style={{ width: railWidth(layout) }}>
          <Rail
            view={view}
            collapsed={collapsed}
            total={info?.count ?? memories.length}
            labels={info?.labels ?? []}
            libraryPath={info?.path ?? ""}
            dropletConnected={dropletConnected}
            dropletError={dropletError}
            recording={recording}
            recordLevels={recordLevels}
            recordBusy={recordBusy}
            onToggleRecord={() => void toggleRecord()}
            onPrimeRecord={primeRecord}
            onImport={() => void onImport()}
            onSelect={(v) => {
              setView(v);
              setQuery("");
            }}
          />
        </div>
        {/* The rail's edge: a line that drags while the rail is open, and the
            button that opens and shuts it. */}
        {layout.railOpen ? (
          <Divider
            label={strings.rail.resize}
            value={layout.rail}
            min={RAIL_MIN_OPEN}
            max={RAIL_MAX}
            clamp={clampRail}
            onChange={(rail) => setLayout({ rail })}
            onReset={() => setLayout({ rail: DEFAULT_LAYOUT.rail })}
          />
        ) : (
          <div className="divider divider--fixed" />
        )}
        <button
          type="button"
          className="railtoggle"
          style={{ left: `calc(var(--titlebar-inset) + ${railWidth(layout)}px)` }}
          aria-expanded={layout.railOpen}
          aria-label={layout.railOpen ? strings.rail.shut : strings.rail.open}
          title={layout.railOpen ? strings.rail.shut : strings.rail.open}
          onClick={() => setLayout({ railOpen: !layout.railOpen })}
        >
          <ChevronIcon className={`icon railtoggle__icon${layout.railOpen ? " railtoggle__icon--open" : ""}`} />
        </button>
        <div className="stage">
          {/* The same on every page: the name at the left, and at the right what
              Lake is doing, only while it is doing something. */}
          <header className="statusbar">
            <h1 className="statusbar__title ellipsis">{pageTitle}</h1>
            <div className="statusbar__status">
              <StatusPill status={status} busy={actionBusy || modelDownloading} onAction={onStatusAction} />
              <UpdateChip update={update} busyReason={updateBusyReason} onRestart={updateRestart} />
            </div>
          </header>
          <div className="stage__body">{body}</div>
        </div>
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} entries={menu.entries} onClose={closeMenu} />}
      <DropOverlay active={dropActive} />
    </div>
  );
}
