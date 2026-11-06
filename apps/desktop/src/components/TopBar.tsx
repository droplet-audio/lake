import type { RefObject } from "react";
import type { Status } from "../api/types";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";
import { CloseIcon, SearchIcon } from "./Icons";
import { StatusPill } from "./StatusPill";

interface Props {
  status: Status;
  actionBusy: boolean;
  onStatusAction: (action: string) => void;
  onImport: () => void;
  query: string;
  onQueryChange: (q: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  platform: Platform;
}

export function TopBar({ status, actionBusy, onStatusAction, onImport, query, onQueryChange, searchRef, platform }: Props) {
  return (
    <header className="topbar">
      <div className="topbar__brand">{strings.appName}</div>
      <div className="topbar__center">
        <StatusPill status={status} busy={actionBusy} onAction={onStatusAction} />
      </div>
      <div className="topbar__right">
        <div className="search">
          <SearchIcon />
          <input
            ref={searchRef}
            className="input search__input"
            type="search"
            value={query}
            placeholder={strings.topbar.searchPlaceholder}
            aria-label={strings.topbar.searchLabel}
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => onQueryChange(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                onQueryChange("");
                e.currentTarget.blur();
              }
            }}
          />
          {query ? (
            <button
              type="button"
              className="search__clear"
              aria-label={strings.topbar.clearSearch}
              onClick={() => {
                onQueryChange("");
                searchRef.current?.focus();
              }}
            >
              <CloseIcon />
            </button>
          ) : (
            <span className="search__hint" aria-hidden="true">
              {platform === "macos" ? strings.topbar.shortcutMac : strings.topbar.shortcutOther}
            </span>
          )}
        </div>
        <button type="button" className="btn" onClick={onImport}>
          {strings.topbar.importButton}
        </button>
      </div>
    </header>
  );
}
