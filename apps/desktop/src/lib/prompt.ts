/** A piece of text with what is selected in it. */
export interface Edit {
  text: string;
  start: number;
  end: number;
}

/** Put `mark` on both sides of the selection (bold, italic), or take it off when it is already there. */
export function wrap({ text, start, end }: Edit, mark: string): Edit {
  const picked = text.slice(start, end);
  const marked = text.slice(start - mark.length, start) === mark && text.slice(end, end + mark.length) === mark;
  if (marked) {
    return { text: text.slice(0, start - mark.length) + picked + text.slice(end + mark.length), start: start - mark.length, end: end - mark.length };
  }
  return { text: text.slice(0, start) + mark + picked + mark + text.slice(end), start: start + mark.length, end: end + mark.length };
}

/** Start every selected line with `mark` (a heading, a list), or take it off when they all have it. */
export function lead({ text, start, end }: Edit, mark: string): Edit {
  const from = text.lastIndexOf("\n", start - 1) + 1;
  const stop = text.indexOf("\n", end);
  const to = stop < 0 ? text.length : stop;
  const lines = text.slice(from, to).split("\n");
  const all = lines.every((l) => l.startsWith(mark));
  const next = lines.map((l) => (all ? l.slice(mark.length) : l.startsWith(mark) ? l : mark + l)).join("\n");
  return { text: text.slice(0, from) + next + text.slice(to), start: from, end: from + next.length };
}

/** Drop `piece` in where the selection is. */
export function insert({ text, start, end }: Edit, piece: string): Edit {
  return { text: text.slice(0, start) + piece + text.slice(end), start: start + piece.length, end: start + piece.length };
}
