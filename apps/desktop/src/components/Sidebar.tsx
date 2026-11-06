import type { CategoryCount } from "../api/types";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";

export type View = { kind: "timeline" } | { kind: "category"; name: string } | { kind: "settings" };

interface Props {
  view: View;
  total: number;
  categories: CategoryCount[];
  libraryPath: string;
  platform: Platform;
  onSelect: (view: View) => void;
  onReveal: (path: string) => void;
}

function isActive(view: View, other: View): boolean {
  if (view.kind !== other.kind) return false;
  return view.kind === "category" && other.kind === "category" ? view.name === other.name : true;
}

function NavItem({ label, count, active, onClick }: { label: string; count?: number; active: boolean; onClick: () => void }) {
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
      </button>
    </li>
  );
}

export function Sidebar({ view, total, categories, libraryPath, platform, onSelect, onReveal }: Props) {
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
        <ul className="nav" style={{ padding: 0 }}>
          <NavItem
            label={strings.sidebar.settings}
            active={isActive(view, { kind: "settings" })}
            onClick={() => onSelect({ kind: "settings" })}
          />
        </ul>
        {libraryPath && (
          <>
            <div className="sidebar__path" title={libraryPath}>
              {libraryPath}
            </div>
            <div className="sidebar__reveal">
              <button type="button" className="link" onClick={() => onReveal(libraryPath)}>
                {strings.sidebar.showIn[platform]}
              </button>
            </div>
          </>
        )}
      </div>
    </nav>
  );
}
