// Tags are plain keywords on a memory. A rule adds them ("Tag it idea") and
// another rule can test for them; here they are made findable: "#idea" in the
// search box lists the memories that carry the tag.

/** The tag a search asks for: "#idea" gives "idea". Null for an ordinary search. */
export function tagQuery(query: string): string | null {
  const q = query.trim();
  return q.startsWith("#") ? q.slice(1).trim().toLowerCase() : null;
}

/** The memories with a tag that starts with what was typed, so the list narrows as the word is typed. */
export function withTag<T extends { tags: string[] }>(memories: T[], tag: string): T[] {
  return memories.filter((m) => m.tags.some((t) => t.toLowerCase().startsWith(tag)));
}

/** Every tag in use with how many memories carry it, the most used first, then by name. */
export function tagCounts(memories: { tags: string[] }[]): { tag: string; count: number }[] {
  const counts = new Map<string, number>();
  for (const m of memories) for (const t of new Set(m.tags)) counts.set(t, (counts.get(t) ?? 0) + 1);
  return [...counts].map(([tag, count]) => ({ tag, count })).sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag));
}
