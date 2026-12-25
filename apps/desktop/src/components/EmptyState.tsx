import { strings } from "../strings";
import { ImportIcon, MicIcon, WaveIcon } from "./Icons";

interface Props {
  onRecord: () => void;
  onPrimeRecord: () => void;
  onImport: () => void;
}

export function EmptyState({ onRecord, onPrimeRecord, onImport }: Props) {
  return (
    <div className="empty">
      <WaveIcon className="empty__glyph" />
      <h2 className="empty__title">{strings.empty.title}</h2>
      <p className="empty__body">{strings.empty.body}</p>
      <div className="empty__actions">
        <button type="button" className="btn btn--record" onClick={onRecord} onMouseEnter={onPrimeRecord}>
          <MicIcon />
          {strings.empty.record}
        </button>
        <button type="button" className="btn" onClick={onImport}>
          <ImportIcon />
          {strings.empty.button}
        </button>
      </div>
    </div>
  );
}

export function DropOverlay({ active }: { active: boolean }) {
  if (!active) return null;
  return (
    <div className="drop" aria-hidden="true">
      <div className="drop__box">
        <div className="drop__title">{strings.drop.title}</div>
        <div>{strings.drop.body}</div>
      </div>
    </div>
  );
}
