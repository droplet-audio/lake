/**
 * Enough Markdown to read a report in the app: headings, lists, paragraphs,
 * bold, italic and code. A link shows its words and its address as text; the
 * app opens nothing from a text a model wrote.
 */
export interface Span {
  text: string;
  style?: "bold" | "italic" | "code";
}

export type Block =
  | { kind: "heading"; level: 1 | 2 | 3; spans: Span[] }
  | { kind: "list"; ordered: boolean; items: Span[][] }
  | { kind: "paragraph"; spans: Span[] };

const MARKS: [RegExp, Span["style"]][] = [
  [/^\*\*([^*]+)\*\*/, "bold"],
  [/^__([^_]+)__/, "bold"],
  [/^\*([^*\s][^*]*)\*/, "italic"],
  [/^`([^`]+)`/, "code"],
];

/** One line's text as plain and marked pieces. */
export function spans(line: string): Span[] {
  const out: Span[] = [];
  let plain = "";
  const flush = () => {
    if (plain) out.push({ text: plain });
    plain = "";
  };
  let rest = line;
  while (rest) {
    const link = /^\[([^\]]+)\]\(([^)\s]+)\)/.exec(rest);
    if (link) {
      plain += link[1] === link[2] ? link[2] : `${link[1]} (${link[2]})`;
      rest = rest.slice(link[0].length);
      continue;
    }
    const mark = MARKS.map(([re, style]) => ({ m: re.exec(rest), style })).find((x) => x.m);
    if (mark?.m) {
      flush();
      out.push({ text: mark.m[1], style: mark.style });
      rest = rest.slice(mark.m[0].length);
      continue;
    }
    plain += rest[0];
    rest = rest.slice(1);
  }
  flush();
  return out;
}

/** A text as blocks, in order. */
export function blocks(text: string): Block[] {
  const out: Block[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length > 0) out.push({ kind: "paragraph", spans: spans(para.join(" ")) });
    para = [];
  };
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    const heading = /^(#{1,6})\s+(.*)$/.exec(line);
    const item = /^(?:[-*•]|(\d+)[.)])\s+(.*)$/.exec(line);
    if (!line) {
      flush();
    } else if (heading) {
      flush();
      out.push({ kind: "heading", level: Math.min(heading[1].length, 3) as 1 | 2 | 3, spans: spans(heading[2]) });
    } else if (item) {
      flush();
      const ordered = item[1] !== undefined;
      const last = out[out.length - 1];
      if (last?.kind === "list" && last.ordered === ordered) last.items.push(spans(item[2]));
      else out.push({ kind: "list", ordered, items: [spans(item[2])] });
    } else {
      para.push(line);
    }
  }
  flush();
  return out;
}
