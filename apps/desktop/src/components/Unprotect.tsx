import { useEffect, useRef, useState, type FormEvent } from "react";
import type { LakeApi } from "../api/types";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { FingerprintIcon, LockIcon } from "./Icons";

/**
 * All the window shows after "Protect this library" was switched off in
 * Settings and Lake started again: the passphrase is asked for (or the 24
 * recovery words, or a fingerprint where one opens the library), and then
 * every file is unlocked. Until it is given nothing is changed, and "Keep it
 * protected" leaves the library as it is. `unfinished`: the unlocking was
 * started before and cut off, so there is no way back, only on.
 */
export function Unprotect({
  path,
  unfinished,
  touchId,
  api,
  onDone,
  onCancel,
}: {
  path: string;
  unfinished: boolean;
  touchId: boolean;
  api: Pick<LakeApi, "unprotectLibrary" | "unprotectWithTouchId" | "cancelUnprotecting" | "onUnprotecting">;
  onDone: () => void;
  onCancel: () => void;
}) {
  const t = strings.unprotect;
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!busy) input.current?.focus();
  }, [busy]);
  useEffect(() => {
    const off = api.onUnprotecting((done, of) => setProgress([done, of]));
    return () => void off.then((f) => f());
  }, [api]);

  const turnOff = (ask: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    ask()
      .then(onDone)
      .catch((err: unknown) => {
        setError(errorMessage(err));
        setProgress(null);
        setBusy(false);
      })
      // what was typed is not kept either way
      .finally(() => setSecret(""));
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (secret) turnOff(() => api.unprotectLibrary(secret));
  };

  const cancel = () => {
    setBusy(true);
    api
      .cancelUnprotecting()
      .then(onCancel)
      .catch((err: unknown) => {
        setError(errorMessage(err));
        setBusy(false);
      });
  };

  if (busy && progress) {
    return (
      <div className="unlock protect" aria-busy>
        <LockIcon className="unlock__glyph" />
        <h1 className="unlock__title">{t.unlockingTitle}</h1>
        <p className="unlock__body" role="status">
          {t.unlocking(progress[0], progress[1])}
        </p>
        <progress className="protect__bar" value={progress[0]} max={Math.max(progress[1], 1)} />
      </div>
    );
  }

  return (
    <form className="unlock protect" onSubmit={submit}>
      <LockIcon className="unlock__glyph" />
      <h1 className="unlock__title">{t.title}</h1>
      <p className="unlock__body">{unfinished ? t.unfinished : t.body}</p>
      <div className="unlock__row">
        <input
          className="input unlock__input"
          type="password"
          aria-label={strings.unlock.label}
          placeholder={strings.unlock.label}
          ref={input}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          value={secret}
          disabled={busy}
          onChange={(e) => {
            setSecret(e.target.value);
            setError(null);
          }}
        />
        <button type="submit" className="btn btn--primary" disabled={busy || !secret}>
          {busy ? t.checking : t.turnOff}
        </button>
      </div>
      {touchId && (
        <button type="button" className="btn btn--quiet" disabled={busy} onClick={() => turnOff(() => api.unprotectWithTouchId())}>
          <FingerprintIcon />
          {strings.unlock.touchId}
        </button>
      )}
      {!unfinished && (
        <button type="button" className="btn btn--quiet" disabled={busy} onClick={cancel}>
          {t.keep}
        </button>
      )}
      <p className="unlock__error" role="alert">
        {error}
      </p>
      <p className="unlock__where mono">{strings.unlock.where(path)}</p>
    </form>
  );
}
