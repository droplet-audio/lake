import type { CategoryCount } from "../api/types";
import { strings } from "../strings";
import { GearIcon } from "./Icons";

export type View = { kind: "timeline" } | { kind: "category"; name: string } | { kind: "settings" } | { kind: "droplet" };

interface Props {
  view: View;
  total: number;
  categories: CategoryCount[];
  libraryPath: string;
  /** null while unknown */
  dropletConnected: boolean | null;
  onSelect: (view: View) => void;
}

function isActive(view: View, other: View): boolean {
  if (view.kind !== other.kind) return false;
  return view.kind === "category" && other.kind === "category" ? view.name === other.name : true;
}

function NavItem({
  label,
  count,
  active,
  onClick,
  dot,
}: {
  label: string;
  count?: number;
  active: boolean;
  onClick: () => void;
  dot?: { on: boolean; title: string };
}) {
  return (
    <li>
      <button
        type="button"
        className={`nav__item${active ? " nav__item--active" : ""}`}
        aria-current={active ? "page" : undefined}
        onClick={onClick}
      >
        <span className="nav__label">{label}</span>
        {count !== undefined && <span className="nav__count">{count}</span>}
        {dot && <span className={`nav__dot${dot.on ? " nav__dot--on" : ""}`} title={dot.title} aria-label={dot.title} />}
      </button>
    </li>
  );
}

export function Sidebar({ view, total, categories, libraryPath, dropletConnected, onSelect }: Props) {
  // Only categories that hold something are worth a row; the full list lives in Settings.
  const shown = categories.filter((c) => c.count > 0);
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
            dot={
              dropletConnected === null
                ? undefined
                : { on: dropletConnected, title: dropletConnected ? strings.droplet.connected : strings.droplet.notConnected }
            }
          />
        </ul>
        {shown.length > 0 && (
          <>
            <div className="sidebar__heading">{strings.sidebar.categories}</div>
            <ul className="nav">
              {shown.map((c) => (
                <NavItem
                  key={c.name}
                  label={c.name}
                  count={c.count}
                  active={isActive(view, { kind: "category", name: c.name })}
                  onClick={() => onSelect({ kind: "category", name: c.name })}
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
