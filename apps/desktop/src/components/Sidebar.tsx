import type { LabelInfo } from "../api/types";
import { strings } from "../strings";
import { GearIcon } from "./Icons";

export type View = { kind: "timeline" } | { kind: "label"; id: string } | { kind: "settings" } | { kind: "droplet" };

interface Props {
  view: View;
  total: number;
  labels: LabelInfo[];
  libraryPath: string;
  /** null while unknown */
  dropletConnected: boolean | null;
  onSelect: (view: View) => void;
}

function isActive(view: View, other: View): boolean {
  if (view.kind !== other.kind) return false;
  return view.kind === "label" && other.kind === "label" ? view.id === other.id : true;
}

interface NavItemProps {
  label: string;
  count?: number;
  active: boolean;
  /** A label's colour dot before the name. */
  labelDot?: string;
  /** A dot and a word after the name (whether the Droplet is plugged in). */
  state?: { on: boolean; text: string };
  title?: string;
  onClick: () => void;
}

function NavItem({ label, count, active, labelDot, state, title, onClick }: NavItemProps) {
  return (
    <li>
      <button
        type="button"
        className={`nav__item${active ? " nav__item--active" : ""}`}
        aria-current={active ? "page" : undefined}
        title={title}
        onClick={onClick}
      >
        {labelDot && <span className={`label-dot label-dot--${labelDot}`} aria-hidden="true" />}
        <span className="nav__label">{label}</span>
        {count !== undefined && <span className="nav__count">{count}</span>}
        {state && (
          <span className={`nav__state${state.on ? " nav__state--on" : ""}`}>
            <span className="nav__dot" aria-hidden="true" />
            {state.text}
          </span>
        )}
      </button>
    </li>
  );
}

export function Sidebar({ view, total, labels, libraryPath, dropletConnected, onSelect }: Props) {
  // Only labels that hold something are worth a row; what each means is in Settings.
  const shown = labels.filter((l) => l.count > 0);
  return (
    <nav className="sidebar" aria-label={strings.a11y.sidebar}>
      <div className="sidebar__scroll">
        <ul className="nav">
          <NavItem
            label={strings.sidebar.timeline}
            count={total}
            active={isActive(view, { kind: "timeline" })}
            onClick={() => onSelect({ kind: "timeline" })}
          />
          <NavItem
            label={strings.droplet.nav}
            active={isActive(view, { kind: "droplet" })}
            onClick={() => onSelect({ kind: "droplet" })}
            state={
              dropletConnected === null
                ? undefined
                : { on: dropletConnected, text: dropletConnected ? strings.droplet.connected : strings.droplet.notConnected }
            }
          />
        </ul>
        {shown.length > 0 && (
          <>
            <div className="sidebar__heading">{strings.sidebar.labels}</div>
            <ul className="nav">
              {shown.map((l) => (
                <NavItem
                  key={l.id}
                  label={strings.labelPlural[l.id] ?? l.name}
                  count={l.count}
                  labelDot={l.id}
                  title={l.description}
                  active={isActive(view, { kind: "label", id: l.id })}
                  onClick={() => onSelect({ kind: "label", id: l.id })}
                />
              ))}
            </ul>
          </>
        )}
      </div>
      <div className="sidebar__footer">
        <button
          type="button"
          className={`iconbtn iconbtn--quiet${isActive(view, { kind: "settings" }) ? " iconbtn--active" : ""}`}
          title={libraryPath ? `${strings.sidebar.settingsHint} · ${libraryPath}` : strings.sidebar.settingsHint}
          aria-label={strings.sidebar.settings}
          aria-current={isActive(view, { kind: "settings" }) ? "page" : undefined}
          onClick={() => onSelect({ kind: "settings" })}
        >
          <GearIcon />
        </button>
      </div>
    </nav>
  );
}
