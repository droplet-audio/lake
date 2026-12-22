import type { RefObject } from "react";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";
import { CloseIcon, SearchIcon } from "./Icons";

interface Props {
  query: string;
  onQueryChange: (q: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  platform: Platform;
}

export function SearchField({ query, onQueryChange, searchRef, platform }: Props) {
  return (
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
  );
}
