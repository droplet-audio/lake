import { useEffect, useRef, useState, type FormEvent } from "react";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { FingerprintIcon, LockIcon } from "./Icons";

/**
 * All the window shows of a protected library until it is unlocked: one
 * field for the passphrase (or the 24 recovery words). `onUnlock` rejects
 * with a sentence when what was typed does not open the library.
 */
export function Unlock({
  path,
  onUnlock,
  onTouchId,
}: {
  path: string;
  onUnlock: (secret: string) => Promise<void>;
  /** Given when a fingerprint opens this library: asked for once as the screen appears, and again from its button. */
  onTouchId?: () => Promise<void>;
}) {
  const t = strings.unlock;
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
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
        setBusy(false);
      })
      .finally(() => setSecret(""));
  };

  return (
    <form className="unlock" onSubmit={submit}>
      <LockIcon className="unlock__glyph" />
      <h1 className="unlock__title">{t.title}</h1>
      <p className="unlock__body">{t.body}</p>
      <div className="unlock__row">
        <input
          className="input unlock__input"
          type="password"
          aria-label={t.label}
          placeholder={t.label}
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
          {busy ? t.opening : t.open}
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
