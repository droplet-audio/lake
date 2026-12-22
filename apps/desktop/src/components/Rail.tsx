import type { ReactNode } from "react";
import type { LabelInfo, RecordingStatus } from "../api/types";
import { strings } from "../strings";
import { DropletIcon, GearIcon, ImportIcon, LakeMark, RulesIcon, TimelineIcon, TodayIcon } from "./Icons";
import { RecordButton } from "./RecordButton";

export type View =
  | { kind: "today" }
  | { kind: "timeline" }
  | { kind: "label"; id: string }
  | { kind: "rules" }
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
  /** USB could not be asked: a red dot instead of grey or green. */
  dropletError: boolean;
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
  /** The note is words, not a count: it is left out when the rail is dragged too narrow for both. */
  wordNote?: boolean;
  title?: string;
  active?: boolean;
  onClick: () => void;
}

function Item({ icon, label, note, wordNote, title, active, onClick }: ItemProps) {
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
        {note && <span className={`rail__note${wordNote ? " rail__note--word" : ""}`}>{note}</span>}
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
  view, collapsed, total, labels, libraryPath, dropletConnected, dropletError,
  recording, recordLevels, recordBusy, onToggleRecord, onPrimeRecord, onImport, onSelect,
}: Props) {
  // Only labels that hold something are worth a row; what each means is in Settings.
  const shown = labels.filter((l) => l.count > 0);
  const droplet =
    dropletError ? strings.droplet.usbError
    : dropletConnected === null ? undefined
    : dropletConnected ? strings.droplet.connected
    : strings.droplet.notConnected;
  const dropletDot = dropletError ? "error" : dropletConnected ? "on" : "off";
  return (
    <nav className={`rail${collapsed ? " rail--collapsed" : ""}`} aria-label={strings.a11y.sidebar}>
      <div className="rail__brand">
        <LakeMark />
        <span className="wordmark rail__wordmark">{strings.wordmark}</span>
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
            icon={<RulesIcon />}
            label={strings.rules.title}
            active={isActive(view, { kind: "rules" })}
            onClick={() => onSelect({ kind: "rules" })}
          />
          <Item
            icon={
              <span className="rail__badged">
                <DropletIcon />
                <span className={`rail__badge rail__badge--${dropletDot}`} aria-hidden="true" />
              </span>
            }
            label={strings.droplet.nav}
            note={droplet}
            wordNote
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
                    <span className="rail__tagbox">
                      <span className={`rail__tag label-dot--${l.id}`} aria-hidden="true" />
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
