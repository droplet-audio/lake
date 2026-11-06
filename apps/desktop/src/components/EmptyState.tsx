import { strings } from "../strings";
import { WaveIcon } from "./Icons";

interface Props {
  onImport: () => void;
}

export function EmptyState({ onImport }: Props) {
  return (
    <div className="empty">
      <WaveIcon className="empty__glyph" />
      <h2 className="empty__title">{strings.empty.title}</h2>
      <p className="empty__body">{strings.empty.body}</p>
      <button type="button" className="btn" onClick={onImport}>
        {strings.empty.button}
      </button>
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
