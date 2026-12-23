import type { RefObject } from "react";
import type { Platform } from "../lib/platform";
import { strings } from "../strings";
import { CloseIcon, SearchIcon } from "./Icons";

interface Props {
  query: string;
  onQueryChange: (q: string) => void;
  searchRef: RefObject<HTMLInputElement | null>;
  platform: Platform;
  /** While a "#tag" search is typed: the tags in use that fit it, to pick from. */
  tags?: { tag: string; count: number }[];
  /** A search is running. */
  busy?: boolean;
  /** The field was entered: a search is likely to follow. */
  onEnter?: () => void;
}

export function SearchField({ query, onQueryChange, searchRef, platform, tags, busy, onEnter }: Props) {
  const asked = query.trim().slice(1).toLowerCase();
  return (
    <>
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
        onFocus={onEnter}
        onChange={(e) => onQueryChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onQueryChange("");
            e.currentTarget.blur();
          }
        }}
      />
      {busy && <span className="search__busy" role="status" aria-label={strings.topbar.searching} />}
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
    {tags && tags.length > 0 && (
      <div className="tags tags--search" role="group" aria-label={strings.tags.inUse}>
        {tags.map(({ tag, count }) => (
          <button
            key={tag}
            type="button"
            className={`tag${tag.toLowerCase() === asked ? " tag--on" : ""}`}
            aria-pressed={tag.toLowerCase() === asked}
            title={strings.tags.search(tag)}
            onClick={() => onQueryChange(`#${tag}`)}
          >
            #{tag}
            <span className="tag__count">{count}</span>
          </button>
        ))}
      </div>
    )}
    </>
  );
}
