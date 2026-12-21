import type { ReactNode } from "react";
import type { LabelInfo, RecordingStatus } from "../api/types";
import { strings } from "../strings";
import { DropletIcon, GearIcon, ImportIcon, LakeMark, MapIcon, TimelineIcon, TodayIcon } from "./Icons";
import { RecordButton } from "./RecordButton";

export type View =
  | { kind: "today" }
  | { kind: "timeline" }
  | { kind: "label"; id: string }
  | { kind: "map" }
  | { kind: "droplet" }
  | { kind: "settings" };

interface Props {
  view: View;
  /** Icons only; the names show as tooltips. */
  collapsed: boolean;
  total: number;
  labels: LabelInfo[];
  libraryPath: string;
  /** null while unknown */
  dropletConnected: boolean | null;
  recording: RecordingStatus;
  recordLevels: number[];
  recordBusy: boolean;
  onToggleRecord: () => void;
  onPrimeRecord: () => void;
  onImport: () => void;
  onSelect: (view: View) => void;
}

function isActive(view: View, other: View): boolean {
  if (view.kind !== other.kind) return false;
  return view.kind === "label" && other.kind === "label" ? view.id === other.id : true;
}

interface ItemProps {
  icon: ReactNode;
  label: string;
  /** Said after the name, small: a count, or whether the Droplet is plugged in. */
  note?: string;
  title?: string;
  active?: boolean;
  onClick: () => void;
}

function Item({ icon, label, note, title, active, onClick }: ItemProps) {
  return (
    <li>
      <button
        type="button"
        className={`rail__item${active ? " rail__item--active" : ""}`}
        aria-current={active ? "page" : undefined}
        aria-label={note ? `${label}, ${note}` : label}
        title={title ?? (note ? `${label} · ${note}` : label)}
        onClick={onClick}
      >
        {icon}
        <span className="rail__label">{label}</span>
        {note && <span className="rail__note">{note}</span>}
      </button>
    </li>
  );
}

/**
 * The strip down the left edge: where you are, the labels, and the three
 * things you do (record, import, settings). Shut it shows icons; dragged open
 * it shows their names too.
 */
export function Rail({
  view, collapsed, total, labels, libraryPath, dropletConnected,
  recording, recordLevels, recordBusy, onToggleRecord, onPrimeRecord, onImport, onSelect,
}: Props) {
  // Only labels that hold something are worth a row; what each means is in Settings.
  const shown = labels.filter((l) => l.count > 0);
  const droplet =
    dropletConnected === null ? undefined : dropletConnected ? strings.droplet.connected : strings.droplet.notConnected;
  return (
    <nav className={`rail${collapsed ? " rail--collapsed" : ""}`} aria-label={strings.a11y.sidebar}>
      <div className="rail__brand">
        <LakeMark />
      </div>
      <div className="rail__scroll">
        <ul className="rail__list">
          <Item
            icon={<TodayIcon />}
            label={strings.rail.today}
            active={isActive(view, { kind: "today" })}
            onClick={() => onSelect({ kind: "today" })}
          />
          <Item
            icon={<TimelineIcon />}
            label={strings.sidebar.timeline}
            note={String(total)}
            active={isActive(view, { kind: "timeline" })}
            onClick={() => onSelect({ kind: "timeline" })}
          />
          <Item
            icon={<MapIcon />}
            label={strings.rail.map}
            active={isActive(view, { kind: "map" })}
            onClick={() => onSelect({ kind: "map" })}
          />
          <Item
            icon={
              <span className="rail__badged">
                <DropletIcon />
                {dropletConnected && <span className="rail__badge" aria-hidden="true" />}
              </span>
            }
            label={strings.droplet.nav}
            note={droplet}
            active={isActive(view, { kind: "droplet" })}
            onClick={() => onSelect({ kind: "droplet" })}
          />
        </ul>
        {shown.length > 0 && (
          <>
            <div className="rail__heading">{strings.sidebar.labels}</div>
            <ul className="rail__list">
              {shown.map((l) => (
                <Item
                  key={l.id}
                  icon={
                    <span className="rail__dotbox">
                      <span className={`label-dot label-dot--${l.id}`} aria-hidden="true" />
                    </span>
                  }
                  label={strings.labelPlural[l.id] ?? l.name}
                  note={String(l.count)}
                  title={`${strings.labelPlural[l.id] ?? l.name} · ${l.count}\n${l.description}`}
                  active={isActive(view, { kind: "label", id: l.id })}
                  onClick={() => onSelect({ kind: "label", id: l.id })}
                />
              ))}
            </ul>
          </>
        )}
      </div>
      <ul className="rail__list rail__actions">
        <li>
          <RecordButton
            recording={recording}
            levels={recordLevels}
            busy={recordBusy}
            compact={collapsed}
            onToggle={onToggleRecord}
            onPrime={onPrimeRecord}
          />
        </li>
        <Item icon={<ImportIcon />} label={strings.topbar.importLabel} title={strings.topbar.importHint} onClick={onImport} />
        <Item
          icon={<GearIcon />}
          label={strings.sidebar.settings}
          title={libraryPath ? `${strings.sidebar.settingsHint} · ${libraryPath}` : strings.sidebar.settingsHint}
          active={isActive(view, { kind: "settings" })}
          onClick={() => onSelect({ kind: "settings" })}
        />
      </ul>
    </nav>
  );
}
