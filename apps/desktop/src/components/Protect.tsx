import { useEffect, useRef, useState, type FormEvent } from "react";
import type { LakeApi } from "../api/types";
import { errorMessage } from "../lib/format";
import { strings } from "../strings";
import { LockIcon } from "./Icons";

/** A passphrase shorter than this is not taken (the backend checks it too). */
const SHORTEST_PASSPHRASE = 8;

type Step = "choose" | "words" | "check" | "locking";

/**
 * All the window shows after "Protect this library" was ticked in Settings
 * and Lake started again: choose a passphrase, write down the 24 recovery
 * words, type three of them back, and the files are locked. Until the last
 * step nothing is written, and "Not now" opens the library as it is.
 */
export function Protect({
  path,
  api,
  onDone,
  onCancel,
}: {
  path: string;
  api: Pick<LakeApi, "prepareProtecting" | "protectLibrary" | "cancelProtecting" | "onProtecting">;
  onDone: () => void;
  onCancel: () => void;
}) {
  const t = strings.protect;
  const [step, setStep] = useState<Step>("choose");
  const [passphrase, setPassphrase] = useState("");
  const [again, setAgain] = useState("");
  const [words, setWords] = useState<string[]>([]);
  const [ask, setAsk] = useState<number[]>([]);
  const [typed, setTyped] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const first = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!busy) first.current?.focus();
  }, [step, busy]);
  useEffect(() => {
    const off = api.onProtecting((done, of) => setProgress([done, of]));
    return () => void off.then((f) => f());
  }, [api]);

  const choose = (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    if ([...passphrase].length < SHORTEST_PASSPHRASE) return setError(t.tooShort(SHORTEST_PASSPHRASE));
    if (passphrase !== again) return setError(t.notTheSame);
    setBusy(true);
    setError(null);
    api
      .prepareProtecting(passphrase)
      .then((made) => {
        setWords(made.words);
        setAsk(made.ask);
        setTyped(made.ask.map(() => ""));
        // the passphrase is with the backend now; the window keeps no copy
        setPassphrase("");
        setAgain("");
        setStep("words");
      })
      .catch((err: unknown) => setError(errorMessage(err)))
      .finally(() => setBusy(false));
  };

  const protect = (e: FormEvent) => {
    e.preventDefault();
    if (busy || typed.some((w) => !w.trim())) return;
    setBusy(true);
    setError(null);
    setStep("locking");
    api
      .protectLibrary(typed)
      .then(() => {
        setWords([]);
        onDone();
      })
      .catch((err: unknown) => {
        setError(errorMessage(err));
        // wrong words change nothing and can be typed again; once the
        // locking has started there is no way back on this screen
        if (progress === null) setStep("check");
        setBusy(false);
      });
  };

  const cancel = () => {
    setBusy(true);
    api
      .cancelProtecting()
      .then(onCancel)
      .catch((err: unknown) => {
        setError(errorMessage(err));
        setBusy(false);
      });
  };

  if (step === "choose") {
    return (
      <form className="unlock protect" onSubmit={choose}>
        <LockIcon className="unlock__glyph" />
        <h1 className="unlock__title">{t.title}</h1>
        <p className="unlock__body">{t.body}</p>
        <ul className="protect__points">
          {t.points.map((point) => (
            <li key={point}>{point}</li>
          ))}
        </ul>
        <div className="protect__fields">
          <input
            className="input unlock__input"
            type="password"
            aria-label={t.passphrase}
            placeholder={t.passphrase}
            ref={first}
            autoComplete="new-password"
            autoCapitalize="off"
            spellCheck={false}
            value={passphrase}
            disabled={busy}
            onChange={(e) => {
              setPassphrase(e.target.value);
              setError(null);
            }}
          />
          <input
            className="input unlock__input"
            type="password"
            aria-label={t.again}
            placeholder={t.again}
            autoComplete="new-password"
            autoCapitalize="off"
            spellCheck={false}
            value={again}
            disabled={busy}
            onChange={(e) => {
              setAgain(e.target.value);
              setError(null);
            }}
          />
        </div>
        <div className="unlock__row">
          <button type="button" className="btn" disabled={busy} onClick={cancel}>
            {t.notNow}
          </button>
          <button type="submit" className="btn btn--primary" disabled={busy || !passphrase || !again}>
            {busy ? t.making : t.next}
          </button>
        </div>
        <p className="unlock__error" role="alert">
          {error}
        </p>
        <p className="unlock__where mono">{strings.unlock.where(path)}</p>
      </form>
    );
  }

  if (step === "words") {
    // down the columns, six to a column, as they are read from paper
    const rows = [0, 1, 2, 3, 4, 5];
    const columns = [0, 1, 2, 3];
    return (
      <div className="unlock protect">
        <h1 className="unlock__title">{t.wordsTitle}</h1>
        <p className="unlock__body">{t.wordsBody}</p>
        <ol className="protect__words mono" aria-label={t.wordsTitle}>
          {rows.flatMap((row) =>
            columns.map((column) => {
              const n = row + column * 6;
              return (
                <li key={n} value={n + 1} style={{ gridRow: row + 1, gridColumn: column + 1 }}>
                  <span className="protect__n">{n + 1}</span> {words[n]}
                </li>
              );
            }),
          )}
        </ol>
        <div className="unlock__row">
          <button type="button" className="btn" disabled={busy} onClick={cancel}>
            {t.notNow}
          </button>
          <button type="button" className="btn btn--primary" autoFocus onClick={() => setStep("check")}>
            {t.written}
          </button>
        </div>
        <p className="unlock__error" role="alert">
          {error}
        </p>
      </div>
    );
  }

  if (step === "check") {
    return (
      <form className="unlock protect" onSubmit={protect}>
        <h1 className="unlock__title">{t.checkTitle}</h1>
        <p className="unlock__body">{t.checkBody}</p>
        <div className="protect__fields">
          {ask.map((n, i) => (
            <input
              key={n}
              className="input unlock__input mono"
              aria-label={t.word(n + 1)}
              placeholder={t.word(n + 1)}
              ref={i === 0 ? first : undefined}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={typed[i] ?? ""}
              onChange={(e) => {
                setTyped(typed.map((w, j) => (j === i ? e.target.value : w)));
                setError(null);
              }}
            />
          ))}
        </div>
        <div className="unlock__row">
          <button type="button" className="btn" onClick={() => setStep("words")}>
            {t.backToWords}
          </button>
          <button type="submit" className="btn btn--primary" disabled={typed.some((w) => !w.trim())}>
            <LockIcon />
            {t.protect}
          </button>
        </div>
        <p className="unlock__error" role="alert">
          {error}
        </p>
      </form>
    );
  }

  return (
    <div className="unlock protect" aria-busy={!error}>
      <LockIcon className="unlock__glyph" />
      <h1 className="unlock__title">{error ? t.stoppedTitle : t.lockingTitle}</h1>
      <p className="unlock__body" role="status">
        {error ? null : progress ? t.locking(progress[0], progress[1]) : t.lockingStart}
      </p>
      {!error && progress && <progress className="protect__bar" value={progress[0]} max={Math.max(progress[1], 1)} />}
      <p className="unlock__error" role="alert">
        {error}
      </p>
    </div>
  );
}
