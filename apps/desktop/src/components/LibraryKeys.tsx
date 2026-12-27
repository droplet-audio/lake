import { useState, type FormEvent } from "react";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { PassphraseAccount, PassphraseField } from "./PassphraseField";
import { RecoveryWords } from "./RecoveryWords";

/** A passphrase shorter than this is not taken (the backend checks it too). */
const SHORTEST_PASSPHRASE = 8;

/**
 * Settings > Library, for a protected library: change its passphrase, and
 * see its 24 recovery words again. Both ask first for what opens the
 * library (the passphrase, the words, or a fingerprint where Touch ID is on),
 * because the window may be open in front of somebody else.
 */
export function LibraryKeys({
  path,
  touchId,
  onChangePassphrase,
  onRecoveryWords,
}: {
  path: string;
  /** A fingerprint opens this library: the passphrase field may then be left empty. */
  touchId: boolean;
  /** `current` is the passphrase now or the 24 words; `null` asks for a fingerprint. */
  onChangePassphrase: (current: string | null, passphrase: string) => Promise<void>;
  onRecoveryWords: (secret: string | null) => Promise<string[]>;
}) {
  const t = strings.settings.library;
  const [open, setOpen] = useState<"change" | "words" | null>(null);
  const [current, setCurrent] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [again, setAgain] = useState("");
  // one button for both new fields: they are compared by eye
  const [shown, setShown] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [changed, setChanged] = useState(false);
  const [words, setWords] = useState<string[] | null>(null);

  const close = () => {
    // nothing typed, and no word, stays in the window
    setOpen(null);
    setCurrent("");
    setPassphrase("");
    setAgain("");
    setShown(false);
    setWords(null);
    setError(null);
    setBusy(false);
  };
  const show = (what: "change" | "words") => {
    close();
    setChanged(false);
    setOpen(what);
  };
  /** What proves the person: what they typed, or with nothing typed a fingerprint. */
  const proof = () => (current === "" && touchId ? null : current);
  const currentLabel = touchId ? t.keysCurrentOrTouchId : t.keysCurrent;

  const change = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    if ([...passphrase].length < SHORTEST_PASSPHRASE) return setError(strings.protect.tooShort(SHORTEST_PASSPHRASE));
    if (passphrase !== again) return setError(strings.protect.notTheSame);
    setBusy(true);
    setError(null);
    onChangePassphrase(proof(), passphrase)
      .then(() => {
        close();
        setChanged(true);
      })
      .catch((err: unknown) => {
        setError(errorMessage(err));
        setBusy(false);
      });
  };

  const reveal = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    onRecoveryWords(proof())
      .then((got) => {
        setWords(got);
        setCurrent("");
      })
      .catch((err: unknown) => setError(errorMessage(err)))
      .finally(() => setBusy(false));
  };

  return (
    <>
      <div className="field">
        <div className="field__label">
          <span>{t.passphrase}</span>
          <span className="field__hint">{changed ? t.passphraseChanged : t.passphraseHint}</span>
        </div>
        <div className="field__control">
          {open !== "change" && (
            <button type="button" className="btn btn--small" onClick={() => show("change")}>
              {t.passphraseChange}
            </button>
          )}
        </div>
        {open === "change" && (
          <form className="keys" onSubmit={change} aria-label={t.passphraseChange}>
            <PassphraseAccount path={path} />
            <div className="keys__field">
              <span className="field__hint">{currentLabel}</span>
              <PassphraseField
                label={currentLabel}
                kind="current"
                value={current}
                disabled={busy}
                onChange={(typed) => {
                  setCurrent(typed);
                  setError(null);
                }}
              />
            </div>
            <div className="keys__field">
              <span className="field__hint">{t.passphraseNew}</span>
              <PassphraseField
                label={t.passphraseNew}
                kind="new"
                value={passphrase}
                disabled={busy}
                shown={shown}
                onShown={setShown}
                onChange={(typed) => {
                  setPassphrase(typed);
                  setError(null);
                }}
              />
            </div>
            <div className="keys__field">
              <span className="field__hint">{t.passphraseAgain}</span>
              <PassphraseField
                label={t.passphraseAgain}
                kind="new"
                value={again}
                disabled={busy}
                shown={shown}
                onShown={setShown}
                onChange={(typed) => {
                  setAgain(typed);
                  setError(null);
                }}
              />
            </div>
            <div className="keys__row">
              <button type="submit" className="btn btn--small btn--primary" disabled={busy || !passphrase || !again || (!current && !touchId)}>
                {busy ? t.passphraseSaving : t.passphraseSave}
              </button>
              <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={close}>
                {t.keysCancel}
              </button>
            </div>
            <p className="keys__error" role="alert">
              {error}
            </p>
          </form>
        )}
      </div>
      <div className="field">
        <div className="field__label">
          <span>{t.words}</span>
          <span className="field__hint">{t.wordsHint}</span>
        </div>
        <div className="field__control">
          {open !== "words" && (
            <button type="button" className="btn btn--small" onClick={() => show("words")}>
              {t.wordsShow}
            </button>
          )}
        </div>
        {open === "words" &&
          (words === null ? (
            <form className="keys" onSubmit={reveal} aria-label={t.wordsShow}>
              <PassphraseAccount path={path} />
              <div className="keys__field">
                <span className="field__hint">{currentLabel}</span>
                <PassphraseField
                  label={currentLabel}
                  kind="current"
                  value={current}
                  disabled={busy}
                  onChange={(typed) => {
                    setCurrent(typed);
                    setError(null);
                  }}
                />
              </div>
              <div className="keys__row">
                <button type="submit" className="btn btn--small btn--primary" disabled={busy || (!current && !touchId)}>
                  {busy ? t.wordsChecking : t.wordsShowNow}
                </button>
                <button type="button" className="btn btn--quiet btn--small" disabled={busy} onClick={close}>
                  {t.keysCancel}
                </button>
              </div>
              <p className="keys__error" role="alert">
                {error}
              </p>
            </form>
          ) : (
            <div className="keys">
              <RecoveryWords words={words} label={t.words} />
              <div className="keys__row">
                <button type="button" className="btn btn--small" autoFocus onClick={close}>
                  {t.wordsHide}
                </button>
              </div>
            </div>
          ))}
      </div>
    </>
  );
}
