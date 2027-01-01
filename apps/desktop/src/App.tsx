import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { apiReady } from "./api";
import type {
  Config,
  KnownVoice,
  LakeApi,
  LibraryInfo,
  LibraryLock,
  Memory,
  MemoryDetail,
  MemorySummary,
  ModelProgressEvent,
  ModelStatus,
  Moment,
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
import { MemoryList, type PickHow, type RowItem } from "./components/MemoryList";
import { Moments } from "./components/Moments";
import { landingOf, openedOf, shownOf, sinceOf, stamp, type Landing, type OpenedResult, type Period } from "./lib/moments";
import { ModelCard } from "./components/ModelCard";
import type { PlayerHandle } from "./components/Player";
import { Rail, type View } from "./components/Rail";
import { SearchField } from "./components/SearchField";
import { Connections } from "./components/Connections";
import { Settings } from "./components/Settings";
import type { SettingsPage } from "./lib/settingsNav";
import { StatusPill } from "./components/StatusPill";
import { arrivalNotice, arrived } from "./lib/arrivals";
import { noticeAfterRecording } from "./lib/recording";
import { Rules } from "./components/Rules";
import { Today } from "./components/Today";
import type { StepActions } from "./components/StepCard";
import { Protect } from "./components/Protect";
import { Unprotect } from "./components/Unprotect";
import { TouchIdOffer } from "./components/TouchIdOffer";
import { Unlock } from "./components/Unlock";
import { UpdateChip } from "./components/UpdateChip";
import { UpdateDialog } from "./components/UpdateDialog";
import { UpdatePrompt } from "./components/UpdatePrompt";
import { dayKey, dayLabel, errorMessage, weekday } from "./lib/format";
import { forgetOffered, markOffered, offersTouchId, wasOffered } from "./lib/touchIdOffer";
import {
  DEFAULT_LAYOUT, LIST_MAX, LIST_MIN, RAIL_MAX, RAIL_MIN_OPEN,
  clampList, clampRail, loadLayout, railWidth, saveLayout, type Layout,
} from "./lib/layout";
import { completed, latestDay, needsYou, type NeedInput } from "./lib/today";
import { deleteEach, NONE, range, still, targets, toggle, type Picked } from "./lib/selection";
import { tagCounts, tagQuery, withTag } from "./lib/tags";
import { currentPlatform } from "./lib/platform";
import { useEvent } from "./lib/useEvent";
import { shouldRestart, updateOffer } from "./lib/updateOffer";
import { strings } from "./strings";
import { ContextMenu, type MenuEntry } from "./components/ContextMenu";
import { ChevronIcon, CloseIcon, TimelineIcon, TrashIcon } from "./components/Icons";
import { menuFor } from "./lib/menu";

/** A search left standing this long without a result opened counts as one that found nothing wanted. */
const STOOD_MS = 2000;

/** A search starts once typing has paused this long; each keystroke before that only resets the wait. */
const SEARCH_PAUSE_MS = 200;

export default function App() {
  const [api, setApi] = useState<LakeApi | null>(null);
  // A protected library is shut until its passphrase is typed: nothing else is asked of it before.
  const [lock, setLock] = useState<LibraryLock | null>(null);
  useEffect(() => {
    apiReady.then((a) => {
      setApi(a);
      a.libraryLock()
        .catch(
          (): LibraryLock => ({
            path: "",
            protected: false,
            locked: false,
            unfinished: false,
            setting_up: false,
            turning_off: null,
            can_protect: false,
            touch_id: "unavailable",
            touch_id_why: null,
          }),
        )
        .then(setLock);
    });
  }, []);
  // Touch ID is offered once by Lake itself: after protecting, or after the passphrase (lib/touchIdOffer).
  const [offering, setOffering] = useState(false);
  if (!api || !lock) return null;
  // Switched off in Settings just before this start (or cut off in an earlier one): the passphrase is asked for that, not to open the library.
  if (lock.turning_off) {
    return (
      <Unprotect
        path={lock.path}
        unfinished={lock.turning_off === "unfinished"}
        touchId={lock.touch_id === "on"}
        api={api}
        onDone={() => {
          forgetOffered(lock.path);
          return api
            .libraryLock()
            .catch((): LibraryLock => ({ ...lock, protected: false, locked: false, turning_off: null, can_protect: true, touch_id: "unavailable" }))
            .then(setLock);
        }}
        onCancel={() => setLock({ ...lock, turning_off: null })}
      />
    );
  }
  if (lock.locked) {
    const opened = (by: "passphrase" | "touch_id") => {
      setOffering(offersTouchId(lock.touch_id, by, wasOffered(lock.path)));
      setLock({ ...lock, locked: false, unfinished: false });
    };
    return (
      <Unlock
        path={lock.path}
        unfinished={lock.unfinished}
        onProgress={api.onProtecting}
        onUnlock={(secret) => api.unlockLibrary(secret).then(() => opened("passphrase"))}
        onTouchId={lock.touch_id === "on" ? () => api.unlockWithTouchId().then(() => opened("touch_id")) : undefined}
      />
    );
  }
  // Ticked in Settings just before this start: the library opens once it is protected, or once that is called off.
  if (lock.setting_up) {
    return (
      <Protect
        path={lock.path}
        api={api}
        // whether a fingerprint can open it from now on is the backend's to say
        onDone={() =>
          api
            .libraryLock()
            .catch((): LibraryLock => ({ ...lock, protected: true, locked: false, setting_up: false, can_protect: false }))
            .then((now) => {
              setOffering(offersTouchId(now.touch_id, "setup", wasOffered(now.path)));
              setLock(now);
            })
        }
        onCancel={() => setLock({ ...lock, setting_up: false })}
      />
    );
  }
  if (offering) {
    return (
      <TouchIdOffer
        path={lock.path}
        onUse={() => api.setTouchId(true).then((touch_id) => setLock({ ...lock, touch_id }))}
        onDone={() => {
          markOffered(lock.path);
          setOffering(false);
        }}
      />
    );
  }
  return <Shell api={api} lock={lock} onTouchId={(on) => api.setTouchId(on).then((touch_id) => setLock({ ...lock, touch_id }))} />;
}

function isEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

/** Opening a memory from a view that has no list lands on the timeline. */
const withList = (v: View): View => (v.kind === "timeline" || v.kind === "label" ? v : { kind: "timeline" });

function Shell({ api, lock, onTouchId }: { api: LakeApi; lock: LibraryLock; onTouchId: (on: boolean) => Promise<void> }) {
  const platform = useMemo(() => currentPlatform(), []);
  const [info, setInfo] = useState<LibraryInfo | null>(null);
  const [status, setStatus] = useState<Status>({ state: "ready" });
  const [memories, setMemories] = useState<MemorySummary[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [models, setModels] = useState<ModelStatus[]>([]);
  const [modelProgress, setModelProgress] = useState<ModelProgressEvent | null>(null);
  const [progress, setProgress] = useState<Record<string, ProgressEvent>>({});
  const [view, setView] = useState<View>({ kind: "today" });
  const [settingsPage, setSettingsPage] = useState<SettingsPage>("general");
  const [layout, setLayoutState] = useState<Layout>(loadLayout);
  const setLayout = useCallback((patch: Partial<Layout>) => {
    setLayoutState((cur) => {
      const next = { ...cur, ...patch };
      saveLayout(next);
      return next;
    });
  }, []);
  // What the newest day's memories hold, read once the Today view asks for it.
  const [dayDetails, setDayDetails] = useState<{ sig: string; inputs: NeedInput[] } | null>(null);
  const [ruleTitles, setRuleTitles] = useState<ReadonlyMap<string, string>>(() => new Map());
  // What rules did to the open memory.
  const [ran, setRan] = useState<{ id: string; items: RuleActivity[] } | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // Several memories picked in the list to act on together, and whether Delete was asked for them.
  const [picked, setPicked] = useState<Picked>(NONE);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [detail, setDetail] = useState<MemoryDetail | null>(null);
  const [detailTick, setDetailTick] = useState(0);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<{ q: string; since: string | null; items: SearchHit[] } | null>(null);
  const [period, setPeriod] = useState<Period>("any");
  // the moment of a search result that was clicked, until another memory or moment is opened
  const [searchesKept, setSearchesKept] = useState<number | null>(null);
  const [trashCount, setTrashCount] = useState<number | null>(null);
  const [opened, setOpened] = useState<{ id: string; moment: Moment; play: boolean; turn: number } | null>(null);
  // A notice is either sticky (an error) or transient: gone when the worker goes idle.
  const [notice, setNoticeState] = useState<{ text: string; transient: boolean } | null>(null);
  const setNotice = useCallback((text: string | null, transient = false) => {
    setNoticeState(text ? { text, transient } : null);
  }, []);
  // Droplet clips that came into the library while Lake was open, until the bar that says so is answered.
  const [arrivedIds, setArrivedIds] = useState<string[]>([]);
  const listed = useRef<MemorySummary[] | null>(null);
  const [dropActive, setDropActive] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [recording, setRecording] = useState<RecordingStatus>({ state: "idle" });
  const [recordLevels, setRecordLevels] = useState<number[]>([]);
  const [recordBusy, setRecordBusy] = useState(false);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  // the update pop-up: the version Update was pressed for, whether that press is
  // still on its way to the backend, and the version the pop-up was closed on
  const [updateAccepted, setUpdateAccepted] = useState<string | null>(null);
  const [updateTrying, setUpdateTrying] = useState(false);
  const [updateDismissed, setUpdateDismissed] = useState<string | null>(null);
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
          // what the library held when Lake opened did not arrive
          const fresh = listed.current ? arrived(listed.current, list) : [];
          listed.current = list;
          if (fresh.length > 0) setArrivedIds((ids) => [...ids, ...fresh]);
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
  // "Past week" and the like; a new search starts at any time again
  const since = useMemo(() => sinceOf(period), [period]);
  const typeQuery = useCallback((q: string) => {
    setQuery(q);
    if (!q.trim()) setPeriod("any");
  }, []);
  // "#idea" lists the memories with that tag; anything else searches the words.
  const tag = tagQuery(trimmedQuery);
  const searchPending = searching && tag === null && (!hits || hits.q !== trimmedQuery || hits.since !== since);
  // A selection only counts while the memory is still in the library.
  const activeId = selectedId && byId.has(selectedId) ? selectedId : null;

  const rows: RowItem[] = useMemo(() => {
    if (tag !== null) return withTag(memories, tag).map((memory) => ({ memory }));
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
  }, [searching, tag, hits, byId, memories, view]);
  // An opened search result lands on its moment: the clicked one, or the memory's best when it was reached by the keyboard.
  const found = useMemo<Landing | null>(() => {
    if (!searching || tag !== null || !activeId) return null;
    const hit = hits?.items.find((h) => h.id === activeId);
    if (!hit) return null;
    return opened?.id === activeId ? landingOf(hit, opened.moment, opened.play, opened.turn) : landingOf(hit, hit, false, 0);
  }, [searching, tag, activeId, hits, opened]);
  const tagsInUse = useMemo(() => tagCounts(memories), [memories]);
  const arrival = useMemo(() => arrivalNotice(arrivedIds, byId, dayKey, dayLabel), [arrivedIds, byId]);
  const tagChoices = useMemo(
    () => (tag === null ? undefined : tagsInUse.filter((t) => t.tag.toLowerCase().startsWith(tag)).slice(0, 12)),
    [tag, tagsInUse],
  );

  const ordered = useMemo(() => rows.map((r) => r.memory.id), [rows]);
  useEffect(() => {
    orderedRef.current = ordered;
  }, [ordered]);
  // A memory the list no longer shows is no longer picked.
  const pickedNow = useMemo(() => still(picked, ordered), [picked, ordered]);
  const pickedIds = useMemo(() => [...pickedNow.ids], [pickedNow]);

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
    if (!trimmedQuery || tag !== null) return;
    const req = { live: true };
    const t = window.setTimeout(() => {
      api
        .search(trimmedQuery, since)
        .then((items) => {
          if (req.live) setHits({ q: trimmedQuery, since, items });
        })
        .catch((e: unknown) => {
          if (req.live) fail(e);
        });
    }, SEARCH_PAUSE_MS);
    return () => {
      req.live = false;
      window.clearTimeout(t);
    };
  }, [api, trimmedQuery, since, tag, fail]);
  // Entering the search field loads the meaning model, so it is there by the first search.
  const warmSearch = useCallback(() => {
    api.warmRouter().catch(() => undefined);
  }, [api]);

  // ---------- picking several ----------

  const clearPick = useCallback(() => {
    setPicked(NONE);
    setConfirmingDelete(false);
  }, []);
  const pick = useCallback(
    (id: string, how: PickHow) => {
      setConfirmingDelete(false);
      if (how === "one") {
        setPicked(NONE);
        select(id);
      } else if (how === "toggle") {
        setPicked((p) => toggle(still(p, orderedRef.current), id, selectedRef.current));
      } else {
        setPicked((p) => range(still(p, orderedRef.current), orderedRef.current, id, selectedRef.current));
      }
    },
    [select],
  );
  const onSettings = view.kind === "settings";
  useEffect(() => {
    if (onSettings) api.searchesKept().then(setSearchesKept, () => undefined);
    if (onSettings) api.trashCount().then(setTrashCount, () => undefined);
  }, [api, onSettings]);
  // Lake keeps what was searched and what was opened from it, where the person lets it (Settings > Search).
  // A result counts as opened once it stood for a while or was played, so results passed with the arrow keys do not.
  const standing = useRef<{ q: string; from: string | null; at: string; items: SearchHit[]; since: number; opened: OpenedResult[] } | null>(null);
  const noteStanding = useCallback(() => {
    const s = standing.current;
    if (s) api.noteSearch(s.at, s.q, shownOf(s.items), s.opened, s.from).catch(() => undefined);
  }, [api]);
  // A search that stood for a while and was left without opening anything is kept too: it did not find what was wanted.
  useEffect(() => {
    const now = searching && tag === null && hits && hits.q === trimmedQuery && hits.since === since ? hits : null;
    const was = standing.current;
    if (was && was.q === now?.q && was.from === now.since) return;
    if (was && was.opened.length === 0 && Date.now() - was.since >= STOOD_MS) noteStanding();
    standing.current = now ? { q: now.q, from: now.since, at: stamp(), items: now.items, since: Date.now(), opened: [] } : null;
  }, [searching, tag, hits, trimmedQuery, since, noteStanding]);
  const countOpen = useCallback(
    (id: string, at: { start_ms: number; end_ms: number }, played: boolean) => {
      const s = standing.current;
      if (!s) return;
      const last = s.opened[s.opened.length - 1];
      if (last && last.id === id && last.start_ms === at.start_ms) {
        if (!played || last.played) return;
        last.played = true;
      } else {
        const o = openedOf(s.items, id, at, played, stamp());
        if (!o) return;
        s.opened.push(o);
      }
      noteStanding();
    },
    [noteStanding],
  );
  const foundId = found ? activeId : null;
  const foundStart = found?.start_ms;
  const foundEnd = found?.end_ms;
  const foundPlay = found?.play;
  const foundTurn = found?.turn;
  useEffect(() => {
    if (!foundId || foundStart === undefined || foundEnd === undefined) return;
    const at = { start_ms: foundStart, end_ms: foundEnd };
    if (foundPlay) {
      countOpen(foundId, at, true);
      return;
    }
    const t = window.setTimeout(() => countOpen(foundId, at, false), STOOD_MS);
    return () => window.clearTimeout(t);
  }, [foundId, foundStart, foundEnd, foundPlay, foundTurn, countOpen]);
  // audio started from the player while a result is open
  const onPlayed = useCallback(() => {
    if (foundId && foundStart !== undefined && foundEnd !== undefined) countOpen(foundId, { start_ms: foundStart, end_ms: foundEnd }, true);
  }, [foundId, foundStart, foundEnd, countOpen]);
  const openMoment = useCallback(
    (hit: SearchHit, moment: Moment, play: boolean) => {
      pick(hit.id, "one");
      setOpened((o) => ({ id: hit.id, moment, play, turn: (o?.turn ?? 0) + 1 }));
    },
    [pick],
  );
  const showTag = useCallback((t: string) => {
    setQuery(`#${t}`);
    setView(withList);
  }, []);
  useEffect(() => {
    if (pickedNow.ids.size === 0) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) clearPick();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pickedNow, clearPick]);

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
        if (st === "recording") setNotice(noticeAfterRecording(r.imported), true);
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
      const text = window.getSelection()?.toString() ?? "";
      const id = el?.closest<HTMLElement>("[data-memory]")?.dataset.memory;
      const memory = id ? memories.find((m) => m.id === id) : undefined;
      // Delete is offered on the rows of the Timeline and of a label's list, for the row or for all that are picked with it
      const doomed = memory && el?.closest(".row") ? targets(pickedNow, memory.id) : [];
      const items = menuFor({
        editable: !!el?.closest("input, textarea, [contenteditable=true]"),
        selection: text.trim() !== "",
        memory: !!memory,
        deletes: doomed.length,
      });
      if (items === null) return;
      e.preventDefault();
      const copy = (text: string) => void navigator.clipboard.writeText(text).catch(fail);
      const entries = items.map((item): MenuEntry =>
        item === "copy" ? { id: item, label: strings.menu.copy, run: () => copy(text) }
        : item === "open" ? { id: item, label: strings.menu.open, run: () => select(memory!.id) }
        : item === "copyTitle" ? { id: item, label: strings.menu.copyTitle, run: () => copy(memory!.title) }
        : item === "delete" ? {
            id: item,
            label: doomed.length > 1 ? strings.menu.deleteMany(doomed.length) : strings.menu.delete,
            icon: <TrashIcon />,
            danger: true,
            // the list asks once more before anything goes
            run: () => {
              setPicked((p) => (p.ids.has(memory!.id) ? p : { ids: new Set([memory!.id]), anchor: memory!.id }));
              setConfirmingDelete(true);
            },
          }
        : { id: item, label: strings.sidebar.showIn[platform], run: () => void reveal(memory!.dir) },
      );
      setMenu(entries.length > 0 ? { x: e.clientX, y: e.clientY, entries } : null);
    };
    document.addEventListener("contextmenu", onContextMenu);
    return () => document.removeEventListener("contextmenu", onContextMenu);
  }, [memories, pickedNow, platform, select, reveal, fail]);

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

  const deleteMemories = useCallback(
    async (ids: string[]) => {
      const { gone, error } = await deleteEach(ids, orderedRef.current, selectedRef.current, api.deleteMemory, setSelectedId);
      if (error !== undefined) fail(error);
      clearPick();
      if (gone.length === 0) return;
      await refresh().catch(fail);
    },
    [api, refresh, fail, clearPick],
  );
  const deleteMemory = useCallback((id: string) => deleteMemories([id]), [deleteMemories]);
  /** Puts a label on every picked memory, or takes it off them all. */
  const labelMemories = useCallback(
    async (ids: string[], label: string, on: boolean) => {
      try {
        for (const id of ids) {
          const m = await api.setLabel(id, label, on);
          setDetail((d) => (d && d.memory.id === id ? { ...d, memory: m } : d));
        }
      } catch (e) {
        fail(e);
      }
      scheduleRefresh();
    },
    [api, scheduleRefresh, fail],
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
  useEvent(api.onUpdate, (info) => {
    setUpdate(info);
    // the offer went away while the pop-up waited on it (a check found nothing
    // after all): forget the press, so a later version is offered afresh
    const s = info.phase.state;
    if (s === "idle" || s === "checking" || s === "up-to-date") setUpdateAccepted(null);
  });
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

  // The pop-up for a new version (lib/updateOffer decides what it shows).
  const offerInput = {
    update,
    accepted: updateAccepted,
    trying: updateTrying,
    dismissed: updateDismissed,
    onSettings: view.kind === "settings",
    busyReason: updateBusyReason,
  };
  const offer = updateOffer(offerInput);
  const restartNow = shouldRestart(offerInput);

  const closeOffer = useCallback((version: string) => {
    setUpdateAccepted(null);
    setUpdateDismissed(version);
  }, []);

  /** Update, and Try again: the pop-up now stays until Lake restarts or the download fails. */
  const acceptOffer = useCallback(
    async (version: string, download: boolean) => {
      setUpdateAccepted(version);
      // a background check may have the download running or finished already
      if (!download) return;
      setUpdateTrying(true);
      try {
        // a failed download comes back as phase "error", which the pop-up shows
        setUpdate(await api.updateDownload());
      } catch (e) {
        closeOffer(version);
        fail(e);
      } finally {
        setUpdateTrying(false);
      }
    },
    [api, fail, closeOffer],
  );

  // Update was pressed and the download is verified: install and reopen, once
  // Lake is idle. If the backend refuses (it knows of work this window does
  // not), the pop-up closes and "Restart to update" stays beside the status.
  const offerVersion = offer?.version ?? null;
  useEffect(() => {
    if (!restartNow || offerVersion === null) return;
    api.updateRestart().catch((e) => {
      closeOffer(offerVersion);
      fail(e);
    });
  }, [api, fail, closeOffer, restartNow, offerVersion]);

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
        const bare: NeedInput = { id: m.id, status: m.status, actions: [], needs: [], done: {} };
        if (m.status !== "done") return bare;
        // one memory that cannot be read must not hide the rest of the day
        const d = await api.getMemory(m.id).catch(() => null);
        if (!d) return bare;
        return { ...bare, actions: d.memory.actions, needs: d.memory.needs ?? [], done: d.memory.done ?? {} };
      }),
    ).then((inputs) => {
      if (req.live) setDayDetails({ sig: daySig, inputs });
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
  const dealtWith = useMemo(() => completed(dayDetails?.inputs ?? []), [dayDetails]);

  // ---------- to-dos and rules ----------

  const applied = useCallback((m: Memory) => {
    setDetail((d) => (d && d.memory.id === m.id ? { ...d, memory: m } : d));
    setDetailTick((t) => t + 1);
  }, []);
  const setDone = useCallback(
    (id: string, todo: string, on: boolean) => void api.setDone(id, todo, on).then(applied).catch(fail),
    [api, applied, fail],
  );
  const steps = useMemo<StepActions>(
    () => ({
      values: (id, rule) => api.stepValues(id, rule),
      setValue: (id, rule, name, value) => api.setStepValue(id, rule, name, value),
      answer: (id, rule, answer, opts) =>
        api.answerStep(id, rule, answer, opts).then((m) => {
          applied(m);
          scheduleRefresh();
        }),
      openConnections: () => {
        setSettingsPage("connections");
        setView({ kind: "settings" });
      },
    }),
    [api, applied, scheduleRefresh],
  );
  const undoRule = useCallback(
    (id: string, rule: string) =>
      api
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

  // search results quote the recording, which needs more room than a list of titles
  const MOMENTS_MIN = 420;
  const showMoments = searching && tag === null;
  const listPane = (
    <section className="listpane" style={{ width: showMoments ? Math.max(layout.list, MOMENTS_MIN) : layout.list }}>
      <header className="listpane__head">
        <SearchField query={query} onQueryChange={typeQuery} searchRef={searchRef} platform={platform} tags={tagChoices} busy={searchPending} onEnter={warmSearch} period={showMoments ? period : undefined} onPeriodChange={setPeriod} />
        {pickedIds.length > 0 && (
          <div className="pickbar" role="toolbar" aria-label={strings.pick.bar}>
            {confirmingDelete ? (
              <span className="confirm pickbar__confirm" role="alertdialog" aria-label={strings.pick.delete}>
                <span>{pickedIds.length === 1 ? strings.pick.confirmOne : strings.pick.confirmMany(pickedIds.length)}</span>
                <span className="pickbar__buttons">
                  <button type="button" className="btn btn--small btn--danger" onClick={() => void deleteMemories(pickedIds)}>
                    {strings.pick.yes}
                  </button>
                  <button type="button" className="btn btn--quiet btn--small" autoFocus onClick={() => (pickedIds.length === 1 ? clearPick() : setConfirmingDelete(false))}>
                    {strings.pick.no}
                  </button>
                </span>
              </span>
            ) : (
              <>
                <span className="pickbar__count">{strings.pick.count(pickedIds.length)}</span>
                <button
                  type="button"
                  className="btn btn--quiet btn--small"
                  title={strings.pick.labelHint}
                  aria-haspopup="menu"
                  onClick={(e) => {
                    const r = e.currentTarget.getBoundingClientRect();
                    const all = (label: string) => pickedIds.every((id) => byId.get(id)?.labels.includes(label));
                    setMenu({
                      x: r.left,
                      y: r.bottom + 4,
                      entries: (info?.labels ?? []).map((l) => ({
                        id: l.id,
                        label: l.name,
                        checked: all(l.id),
                        run: () => void labelMemories(pickedIds, l.id, !all(l.id)),
                      })),
                    });
                  }}
                >
                  {strings.pick.label}
                  <ChevronIcon className="icon pickbar__chevron" />
                </button>
                <button type="button" className="btn btn--quiet btn--small btn--danger" onClick={() => setConfirmingDelete(true)}>
                  <TrashIcon />
                  {strings.pick.delete}
                </button>
                <button type="button" className="pickbar__clear" aria-label={strings.pick.clear} title={strings.pick.clear} onClick={clearPick}>
                  <CloseIcon />
                </button>
              </>
            )}
          </div>
        )}
      </header>
      <div className="list">
      {modelCard}
      {rows.length === 0 ? (
        <div className="list__note">
          {tag !== null
            ? tagsInUse.length === 0 ? strings.tags.none : strings.tags.noneWith(tag)
            : searching
            ? searchPending ? null : period !== "any" && tag === null ? (
                <>
                  {strings.search.noneIn(trimmedQuery, strings.search.periods[period])}{" "}
                  <button type="button" className="link" onClick={() => setPeriod("any")}>{strings.search.anyTime}</button>
                </>
              ) : strings.list.noResults(trimmedQuery)
            : view.kind === "label" ? strings.list.noneWithLabel : null}
        </div>
      ) : showMoments ? (
        <Moments
          hits={hits?.items ?? []}
          memories={byId}
          severalWords={/\s/.test(hits?.q ?? "")}
          selectedId={activeId}
          openAt={found?.start_ms ?? null}
          picked={pickedNow.ids}
          onPick={pick}
          onOpen={openMoment}
        />
      ) : (
        <MemoryList rows={rows} grouped={!searching || tag !== null} selectedId={activeId} progress={progress} labelNames={labelNames} picked={pickedNow.ids} onPick={pick} />
      )}
      </div>
    </section>
  );

  const settingsPane = info && (
    <section className="detail detail--settings">
        <Settings
          page={settingsPage}
          onPage={setSettingsPage}
          config={info.config}
          labels={info.labels}
          onAddLabel={(name) => api.addLabel(name).then(() => refresh())}
          onRemoveLabel={(id) => api.removeLabel(id).then(() => refresh())}
          connections={<Connections api={api} />}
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
          searchesKept={searchesKept}
          onClearSearches={() => api.clearSearches().then(() => setSearchesKept(0), fail)}
          trashCount={trashCount}
          onEmptyTrash={() => api.emptyTrash().then(() => setTrashCount(0), fail)}
          update={update}
          updateBusyReason={updateBusyReason}
          onUpdateCheck={updateCheck}
          onUpdateDownload={updateDownload}
          onUpdatePrefs={updatePrefs}
          onUpdateRestart={updateRestart}
          loginItem={loginItem}
          onLoginItem={changeLoginItem}
          protection={lock}
          onProtect={() => api.beginProtecting()}
          onUnprotect={() => api.beginUnprotecting()}
          onChangePassphrase={api.changePassphrase}
          onRecoveryWords={api.recoveryWords}
          onTouchId={onTouchId}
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
          onTag={showTag}
          onResume={resume}
          onReveal={reveal}
          onDone={setDone}
          ran={ran?.id === currentDetail.memory.id ? ran.items : []}
          onUndoRule={undoRule}
          found={found}
          onPlayed={onPlayed}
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
        <Rules api={api} labels={info?.labels ?? []} onReveal={reveal} onError={fail} onLabelsChanged={refresh} onOpen={select} onUndo={undoRule} />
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
          completed={dealtWith}
          ruleTitles={ruleTitles}
          steps={steps}
          onDone={(id, text) => setDone(id, text, true)}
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
      ) : arrival ? (
        <div className="notice notice--info" role="status">
          <span className="notice__text">{arrival.text}</span>
          <button type="button" className="btn btn--quiet btn--small" onClick={() => setArrivedIds([])}>
            {strings.notice.dismiss}
          </button>
          <button
            type="button"
            className="btn btn--primary btn--small"
            onClick={() => {
              // the whole Timeline, not a search or one label, so the clip is in the list
              setQuery("");
              setPeriod("any");
              setView({ kind: "timeline" });
              setSelectedId(arrival.show);
              setArrivedIds([]);
            }}
          >
            <TimelineIcon />
            {strings.notice.show}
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
              typeQuery("");
              clearPick();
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
      {offer && (
        <UpdateDialog
          offer={offer}
          onClose={() => closeOffer(offer.version)}
          onUpdate={() => void acceptOffer(offer.version, update?.phase.state === "available" || offer.step === "failed")}
        />
      )}
      {menu && <ContextMenu x={menu.x} y={menu.y} entries={menu.entries} onClose={closeMenu} />}
      <DropOverlay active={dropActive} />
    </div>
  );
}
