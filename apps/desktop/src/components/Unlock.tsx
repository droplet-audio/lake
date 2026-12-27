import { useEffect, useRef, useState, type FormEvent } from "react";
import type { LakeApi } from "../api/types";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { FingerprintIcon, LockIcon } from "./Icons";
import { PassphraseAccount, PassphraseField } from "./PassphraseField";

/**
 * All the window shows of a protected library until it is unlocked: one
 * field for the passphrase (or the 24 recovery words). `onUnlock` rejects
 * with a sentence when what was typed does not open the library.
 * `unfinished`: protecting it was started and cut off, and opening it locks
 * the files that are still plain first (`onProgress` says how far that is).
 */
export function Unlock({
  path,
  unfinished = false,
  onProgress,
  onUnlock,
  onTouchId,
}: {
  path: string;
  unfinished?: boolean;
  onProgress?: LakeApi["onProtecting"];
  onUnlock: (secret: string) => Promise<void>;
  /** Given when a fingerprint opens this library: asked for once as the screen appears, and again from its button. */
  onTouchId?: () => Promise<void>;
}) {
  const t = strings.unlock;
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!unfinished || !onProgress) return;
    const off = onProgress((done, of) => setProgress([done, of]));
    return () => void off.then((f) => f());
  }, [unfinished, onProgress]);
  // at first, and again after a passphrase that did not open it
  useEffect(() => {
    if (!busy) input.current?.focus();
  }, [busy]);

  const touch = () => {
    if (!onTouchId || busy) return;
    setBusy(true);
    setError(null);
    onTouchId().catch((err: unknown) => {
      setError(errorMessage(err));
      setProgress(null);
      setBusy(false);
    });
  };
  // once, as the screen appears (a ref, so that a development double mount asks once too)
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current || !onTouchId) return;
    asked.current = true;
    setBusy(true);
    onTouchId().catch((err: unknown) => {
      setError(errorMessage(err));
      setProgress(null);
      setBusy(false);
    });
  }, [onTouchId]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (busy || !secret) return;
    setBusy(true);
    setError(null);
    onUnlock(secret)
      // on success this screen is gone; what was typed is not kept either way
      .catch((err: unknown) => {
        setError(errorMessage(err));
        setProgress(null);
        setBusy(false);
      })
      .finally(() => setSecret(""));
  };

  if (busy && progress) {
    const p = strings.protect;
    return (
      <div className="unlock protect" aria-busy>
        <LockIcon className="unlock__glyph" />
        <h1 className="unlock__title">{p.lockingTitle}</h1>
        <p className="unlock__body" role="status">
          {p.locking(progress[0], progress[1])}
        </p>
        <progress className="protect__bar" value={progress[0]} max={Math.max(progress[1], 1)} />
      </div>
    );
  }

  return (
    <form className="unlock" onSubmit={submit}>
      <LockIcon className="unlock__glyph" />
      <h1 className="unlock__title">{unfinished ? t.unfinishedTitle : t.title}</h1>
      <p className="unlock__body">{unfinished ? t.unfinished : t.body}</p>
      <div className="unlock__row">
        <PassphraseAccount path={path} />
        <PassphraseField
          label={t.label}
          kind="current"
          inputRef={input}
          value={secret}
          disabled={busy}
          onChange={(typed) => {
            setSecret(typed);
            setError(null);
          }}
        />
        <button type="submit" className="btn btn--primary" disabled={busy || !secret}>
          {busy ? t.opening : unfinished ? t.finish : t.open}
        </button>
      </div>
      {onTouchId && (
        <button type="button" className="btn btn--quiet" disabled={busy} onClick={touch}>
          <FingerprintIcon />
          {t.touchId}
        </button>
      )}
      <p className="unlock__error" role="alert">
        {error}
      </p>
      <p className="unlock__where mono">{t.where(path)}</p>
    </form>
  );
}
