import { useState, type Ref } from "react";
import { strings } from "../strings";
import { EyeIcon, EyeOffIcon } from "./Icons";

/**
 * A field for the library's passphrase, wherever the app asks for it or sets
 * it: hidden as it is typed, with a button that shows it, and marked up the
 * way a login form is, so that a password manager or the system's own fill
 * knows what belongs in it. `kind` says which: `current` asks for the
 * passphrase the library has, `new` sets one. With `shown` and `onShown` the
 * button is the caller's, so that two fields show and hide together. The
 * button hands the cursor back to the field: typing goes on, and Enter still
 * sends the form.
 */
export function PassphraseField({
  label,
  kind,
  value,
  onChange,
  disabled,
  inputRef,
  shown,
  onShown,
}: {
  label: string;
  kind: "current" | "new";
  value: string;
  onChange: (value: string) => void;
  disabled?: boolean;
  inputRef?: Ref<HTMLInputElement>;
  shown?: boolean;
  onShown?: (shown: boolean) => void;
}) {
  const t = strings.passphrase;
  const [own, setOwn] = useState(false);
  const visible = shown ?? own;
  return (
    <span className="passphrase">
      <input
        className="input unlock__input passphrase__input"
        type={visible ? "text" : "password"}
        name={kind === "new" ? "new-password" : "password"}
        aria-label={label}
        placeholder={label}
        ref={inputRef}
        autoComplete={kind === "new" ? "new-password" : "current-password"}
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
      />
      <button
        type="button"
        className="iconbtn passphrase__eye"
        aria-label={visible ? t.hide : t.show}
        title={visible ? t.hide : t.show}
        aria-pressed={visible}
        onClick={(e) => {
          (onShown ?? setOwn)(!visible);
          // the field is the element just before this button
          const field = e.currentTarget.previousElementSibling;
          if (field instanceof HTMLInputElement) field.focus();
        }}
      >
        {visible ? <EyeOffIcon /> : <EyeIcon />}
      </button>
    </span>
  );
}

/**
 * The name a password manager files the passphrase under: a login form's
 * user name field, which nobody sees or types in. It is the library's
 * folder, so that two libraries are two entries.
 */
export function PassphraseAccount({ path }: { path: string }) {
  return <input className="passphrase__account" type="text" name="username" autoComplete="username" value={path} readOnly tabIndex={-1} aria-hidden />;
}
