/**
 * Enough Markdown to read a report in the app: headings, lists, tables,
 * paragraphs, bold, italic and code. A link shows its words and its address as text; the
 * app opens nothing from a text a model wrote.
 */
export interface Span {
  text: string;
  style?: "bold" | "italic" | "code";
}

export type Block =
  | { kind: "heading"; level: 1 | 2 | 3; spans: Span[] }
  | { kind: "list"; ordered: boolean; items: Span[][] }
  | { kind: "table"; head: Span[][]; rows: Span[][][] }
  | { kind: "paragraph"; spans: Span[] };

const MARKS: [RegExp, Span["style"]][] = [
  [/^\*\*([^*]+)\*\*/, "bold"],
  [/^__([^_]+)__/, "bold"],
  [/^\*([^*\s][^*]*)\*/, "italic"],
  [/^`([^`]+)`/, "code"],
];

const LINK = /\[([^\]]+)\]\(([^)\s]+)\)/g;

/** One line's text as plain and marked pieces. */
export function spans(line: string): Span[] {
  const out: Span[] = [];
  let plain = "";
  const flush = () => {
    if (plain) out.push({ text: plain });
    plain = "";
  };
  // links first, so that one inside bold text is read too
  let rest = line.replace(LINK, (_, words: string, address: string) => (words === address ? address : `${words} (${address})`));
  while (rest) {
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

/** The cells of a table's line, or nothing when the line is not one. */
function cells(line: string): string[] | undefined {
  if (!line.startsWith("|")) return undefined;
  const inner = line.replace(/^\|/, "").replace(/\|$/, "");
  return inner.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, "|"));
}

/** The line under a table's headings: only bars, dashes and colons. */
const ruled = (line: string) => /^\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?$/.test(line) && line.includes("-");

/** A text as blocks, in order. */
export function blocks(text: string): Block[] {
  const out: Block[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length > 0) out.push({ kind: "paragraph", spans: spans(para.join(" ")) });
    para = [];
  };
  const lines = text.split("\n").map((l) => l.trim());
  for (let n = 0; n < lines.length; n++) {
    const line = lines[n];
    const head = cells(line);
    if (head && ruled(lines[n + 1] ?? "")) {
      flush();
      const rows: Span[][][] = [];
      for (n += 2; n < lines.length && cells(lines[n]); n++) {
        const row = cells(lines[n]) ?? [];
        rows.push(head.map((_, i) => spans(row[i] ?? "")));
      }
      n -= 1;
      out.push({ kind: "table", head: head.map(spans), rows });
      continue;
    }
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
