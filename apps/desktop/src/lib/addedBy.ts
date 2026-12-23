// Which service wrote what a rule added to a memory, and how that reads.
import { strings } from "../strings.ts";

export interface Writer {
  id: string;
  /** The name people know the service by. */
  name: string;
  /** What stands for it on a memory's row: Lake's own mark, not the service's logo. */
  letter: string;
}

const WRITERS: Writer[] = [
  { id: "claude", name: "Claude", letter: "C" },
  { id: "chatgpt", name: "ChatGPT", letter: "G" },
];

/** The services to mark on a memory's row, in the order they added to it. */
export function writers(addedBy: string[] | undefined): Writer[] {
  return (addedBy ?? []).flatMap((id) => WRITERS.find((w) => w.id === id) ?? []);
}

export interface AddedGroup<T> {
  /** "claude", "chatgpt", or "" for what no service wrote. */
  by: string;
  /** The tab's name: "Added by Claude". */
  label: string;
  items: T[];
}

/** What rules added, a group for each service that wrote some of it, in the order each first added. */
export function addedGroups<T extends { by?: string | null }>(additions: T[]): AddedGroup<T>[] {
  const groups: AddedGroup<T>[] = [];
  for (const a of additions) {
    const writer = WRITERS.find((w) => w.id === a.by);
    const by = writer?.id ?? "";
    let group = groups.find((g) => g.by === by);
    if (!group) {
      group = { by, label: writer ? strings.detail.tabAddedBy(writer.name) : strings.detail.tabAdded, items: [] };
      groups.push(group);
    }
    group.items.push(a);
  }
  return groups;
}
