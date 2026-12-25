import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { KnownVoice, SpeakerInfo } from "../api/types";
import { formatDuration } from "../lib/format";
import { suggestions } from "../lib/speakers";
import { strings } from "../strings";
import { PencilIcon } from "./Icons";

const s = strings.speakers;

interface ChipsProps {
  speakers: SpeakerInfo[];
  colors: Map<string, string>;
  active: string | null;
  onOpen: (speaker: SpeakerInfo, anchor: HTMLElement) => void;
}

/** Who spoke, and for how long; a chip opens the naming popover. */
export function SpeakerChips({ speakers, colors, active, onOpen }: ChipsProps) {
  if (speakers.length === 0) return null;
  return (
    <ul className="speakers" aria-label={s.listLabel}>
      {speakers.map((sp) => (
        <li key={sp.id}>
          <button
            type="button"
            className={`speaker-chip${sp.me ? " speaker-chip--me" : ""}`}
            style={{ "--speaker": colors.get(sp.id) } as React.CSSProperties}
            aria-haspopup="dialog"
            aria-expanded={active === sp.id}
            title={s.why(sp)}
            onClick={(e) => onOpen(sp, e.currentTarget)}
          >
            <span className="speaker-chip__dot" aria-hidden="true" />
            <span className="speaker-chip__name">{sp.label}</span>
            <span className="speaker-chip__time mono">{formatDuration(sp.talk_ms)}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

interface PopoverProps {
  speaker: SpeakerInfo;
  anchor: HTMLElement;
  all: SpeakerInfo[];
  voices: KnownVoice[];
  onName: (name: string) => Promise<void>;
  onRename: (voice: string, name: string) => Promise<void>;
  onClose: () => void;
}

/**
 * "Who is this?": type a name or pick someone Lake knows. Naming teaches Lake
 * the voice, so the next recording with it carries the name. For a person
 * Lake already knows, the name can also be changed everywhere at once.
 */
export function SpeakerPopover({ speaker, anchor, all, voices, onName, onRename, onClose }: PopoverProps) {
  const known = speaker.voice_id && !speaker.me ? voices.find((v) => v.id === speaker.voice_id) ?? null : null;
  const [mode, setMode] = useState<"name" | "rename">("name");
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);

  useLayoutEffect(() => {
    const r = anchor.getBoundingClientRect();
    const w = box.current?.offsetWidth ?? 280;
    const h = box.current?.offsetHeight ?? 200;
    const left = Math.max(8, Math.min(r.left, window.innerWidth - w - 8));
    const below = r.bottom + 6;
    const top = below + h > window.innerHeight - 8 ? Math.max(8, r.top - h - 6) : below;
    setPos({ top, left });
  }, [anchor, mode]);

  // focus once placed: a hidden input cannot take focus
  const placed = pos !== null;
  useEffect(() => {
    if (placed) input.current?.focus();
  }, [placed, mode]);

  useEffect(() => {
    const down = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!box.current?.contains(t) && !anchor.contains(t)) onClose();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (mode === "rename") setMode("name");
        else onClose();
      }
    };
    window.addEventListener("mousedown", down);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", down);
      window.removeEventListener("keydown", key);
    };
  }, [anchor, mode, onClose]);

  const taken = all.filter((x) => x.id !== speaker.id).map((x) => x.label);
  const offers = mode === "name" ? suggestions(voices, [...taken, speaker.label], draft) : [];
  const canBeMe = mode === "name" && !speaker.me && !offers.some((v) => v.me) && !voices.some((v) => v.me) && (!draft || "me".includes(draft.trim().toLowerCase()));

  const submit = async (name: string) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      if (mode === "rename" && known) await onRename(known.id, name);
      else await onName(name);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      ref={box}
      className="popover speaker-pop"
      role="dialog"
      aria-label={s.dialogLabel(speaker.label)}
      style={pos ? { top: pos.top, left: pos.left } : { visibility: "hidden" }}
    >
      <div className="speaker-pop__head">
        <span className="speaker-pop__title">{mode === "rename" && known ? s.renameTitle(known.name) : speaker.label}</span>
        <span className="speaker-pop__why">
          {mode === "rename" ? s.renameHint : `${s.talks(formatDuration(speaker.talk_ms))} · ${s.why(speaker)}`}
        </span>
      </div>
      <form
        className="speaker-pop__form"
        onSubmit={(e) => {
          e.preventDefault();
          const name = draft.trim();
          if (name) void submit(name);
        }}
      >
        <input
          ref={input}
          className="input"
          value={draft}
          placeholder={mode === "rename" ? (known?.name ?? "") : s.placeholder}
          aria-label={mode === "rename" ? s.renameLabel : s.nameLabel}
          disabled={busy}
          onChange={(e) => setDraft(e.target.value)}
        />
      </form>
      {(offers.length > 0 || canBeMe) && (
        <ul className="speaker-pop__offers" aria-label={s.suggestions}>
          {canBeMe && (
            <li>
              <button type="button" className="offer offer--me" disabled={busy} onClick={() => void submit("me")}>
                {s.thisIsMe}
              </button>
            </li>
          )}
          {offers.map((v) => (
            <li key={v.id}>
              <button type="button" className="offer" disabled={busy} onClick={() => void submit(v.me ? "me" : v.name)}>
                {v.me ? s.thisIsMe : v.name}
              </button>
            </li>
          ))}
        </ul>
      )}
      {mode === "name" && (speaker.voice_id || speaker.source === "wearer-mics") && (
        <div className="speaker-pop__actions">
          {known && (
            <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={() => { setDraft(known.name); setMode("rename"); }}>
              <PencilIcon />
              {s.renameEverywhere(known.name)}
            </button>
          )}
          <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={() => void submit("")}>
            {speaker.me ? s.notMe : s.notThem(speaker.label)}
          </button>
        </div>
      )}
      {error && <p className="speaker-pop__error" role="alert">{error}</p>}
    </div>
  );
}
