import { useEffect, useRef } from "react";
import { strings } from "../strings";

interface Props {
  host: string;
  onAnswer: (auto: boolean) => void;
}

/** Asked once, on a build whose consent mode is "ask". Yes is the default button. */
export function UpdatePrompt({ host, onAnswer }: Props) {
  const yes = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // the default answer has focus, so Return accepts it, without stealing a field the person is typing in
    if (!(document.activeElement instanceof HTMLInputElement)) yes.current?.focus({ preventScroll: true });
  }, []);
  return (
    <div className="notice notice--info" role="region" aria-label={strings.update.promptTitle}>
      <span className="notice__text">
        <strong>{strings.update.promptTitle}</strong> {strings.update.promptBody(host)}
      </span>
      <button type="button" className="btn btn--quiet btn--small" onClick={() => onAnswer(false)}>
        {strings.update.promptNo}
      </button>
      <button ref={yes} type="button" className="btn btn--primary btn--small" onClick={() => onAnswer(true)}>
        {strings.update.promptYes}
      </button>
    </div>
  );
}
