import { useState } from "react";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { FingerprintIcon, LockIcon } from "./Icons";

/**
 * Asked once for a protected library that a fingerprint could open: as the last step of
 * protecting it, or after the passphrase opened it. `onUse` turns it on (the system asks for
 * the fingerprint) and rejects with a sentence when that did not work; either answer ends
 * in `onDone`.
 */
export function TouchIdOffer({ path, onUse, onDone }: { path: string; onUse: () => Promise<void>; onDone: () => void }) {
  const t = strings.touchIdOffer;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const use = () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    onUse().then(onDone, (err: unknown) => {
      setError(errorMessage(err));
      setBusy(false);
    });
  };
  return (
    <div className="unlock">
      <LockIcon className="unlock__glyph" />
      <h1 className="unlock__title">{t.title}</h1>
      <p className="unlock__body">{t.body}</p>
      <div className="unlock__row">
        <button type="button" className="btn btn--primary" autoFocus disabled={busy} onClick={use}>
          <FingerprintIcon />
          {busy ? t.asking : t.use}
        </button>
        <button type="button" className="btn" disabled={busy} onClick={onDone}>
          {t.notNow}
        </button>
      </div>
      <p className="unlock__error" role="alert">
        {error}
      </p>
      <p className="unlock__where">{t.later}</p>
      <p className="unlock__where mono">{strings.unlock.where(path)}</p>
    </div>
  );
}
